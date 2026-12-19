package service

import (
	"context"
	"maps"
	"math"
	"slices"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type maintenance struct {
	db         *mongo.Database
	cfg, scope bson.M
}

const affinityEpsilon = 0.000001

func snapshot(row bson.M) bson.M {
	f := bson.M{"_id": store.MongoID(rateID(row))}
	if field(row, "updatedDate") != "" {
		f["updatedDate"] = row["updatedDate"]
	}
	return f
}

func bulkDerived(ctx context.Context, c *mongo.Collection, writes []mongo.WriteModel) (int64, error) {
	if len(writes) == 0 {
		return 0, nil
	}
	r, err := c.BulkWrite(ctx, writes, options.BulkWrite().SetOrdered(false))
	if err != nil {
		return 0, err
	}
	return r.MatchedCount, nil
}
func (m maintenance) updateScores(ctx context.Context, collection, key string, rows []bson.M, eval func(bson.M) (float64, float64)) ([]string, error) {
	var writes []mongo.WriteModel
	var targets []string
	for _, row := range rows {
		a, b := eval(row)
		if math.Abs(number(row["affinity"], 0)-a) <= affinityEpsilon && math.Abs(number(row["boost"], 0)-b) <= affinityEpsilon {
			continue
		}
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(snapshot(row)).SetUpdate(bson.M{"$set": bson.M{"affinity": a, "boost": b}}))
		targets = append(targets, field(row, key))
	}
	n, err := bulkDerived(ctx, m.db.Collection(collection), writes)
	if err != nil || n == int64(len(writes)) {
		return nil, err
	}
	// Only a concurrent edit needs another read. Leave updatedDate under the editor's control.
	pending := map[string]bool{}
	for _, id := range targets {
		pending[id] = true
	}
	versions := map[store.MongoID]bson.M{}
	for _, row := range rows {
		if pending[field(row, key)] {
			versions[store.MongoID(rateID(row))] = row
		}
	}
	latest, err := store.Find[bson.M](ctx, m.db.Collection(collection), bson.M{"_id": bson.M{"$in": slices.Collect(maps.Keys(versions))}}, options.Find().SetProjection(bson.M{"updatedDate": 1}))
	if err != nil {
		return nil, err
	}
	for _, row := range latest {
		if row["updatedDate"] == versions[store.MongoID(rateID(row))]["updatedDate"] {
			delete(versions, store.MongoID(rateID(row)))
		}
	}
	var conflicts []string
	for _, row := range versions {
		conflicts = append(conflicts, field(row, key))
	}
	return util.DistinctIDs(conflicts), nil
}

func (m maintenance) events(ctx context.Context, ids []string, users map[string]participantScore) ([]string, error) {
	q := bson.M{"workspaceGroupId": m.scope}
	if users == nil {
		if len(ids) == 0 {
			return nil, nil
		}
		q["sourceId"] = bson.M{"$in": ids}
	}
	events, err := store.Find[bson.M](ctx, m.db.Collection("events"), q, options.Find().SetProjection(eventScoreFields()))
	if err != nil || len(events) == 0 {
		return nil, err
	}
	owners := make([]string, 0, len(events))
	for _, row := range events {
		owners = append(owners, field(row, "sourceId"))
	}
	members, err := store.Find[bson.M](ctx, m.db.Collection("activityMembers"), bson.M{"ownerType": "event", "ownerId": bson.M{"$in": util.DistinctIDs(owners)}, "status": "accepted"}, options.Find().SetProjection(bson.M{"ownerId": 1, "userId": 1}))
	if err != nil {
		return nil, err
	}
	byEvent := map[string][]string{}
	for _, p := range members {
		k := field(p, "ownerId")
		byEvent[k] = append(byEvent[k], field(p, "userId"))
	}
	if users == nil {
		people := make([]string, 0, len(events)+len(members))
		for _, row := range events {
			people = append(people, field(row, "creatorUserId"))
		}
		for _, p := range members {
			people = append(people, field(p, "userId"))
		}
		users, err = scorePeople(ctx, m.db, m.cfg, util.DistinctIDs(people), nil)
		if err != nil {
			return nil, err
		}
	}
	return m.updateScores(ctx, "events", "sourceId", events, func(row bson.M) (float64, float64) {
		ids := append([]string{field(row, "creatorUserId")}, byEvent[field(row, "sourceId")]...)
		return scoreEvent(m.cfg, row, util.DistinctIDs(ids), users)
	})
}

func (m maintenance) assets(ctx context.Context, ids []string, users map[string]participantScore) ([]string, error) {
	if len(ids) == 0 {
		return nil, nil
	}
	key := "assetId"
	if users != nil {
		key = "ownerUserId"
	}
	assets, err := store.Find[bson.M](ctx, m.db.Collection("assets"), bson.M{key: bson.M{"$in": ids}}, options.Find().SetProjection(assetScoreFields()))
	if err != nil || len(assets) == 0 {
		return nil, err
	}
	owners := map[string]bson.M{}
	if users == nil {
		var ids []string
		for _, row := range assets {
			ids = append(ids, field(row, "ownerUserId"))
		}
		profiles, err := store.Find[bson.M](ctx, m.db.Collection("users"), bson.M{"userId": bson.M{"$in": util.DistinctIDs(ids)}}, options.Find().SetProjection(bson.M{"userId": 1, "affinity": 1, "impressions.host": 1}))
		if err != nil {
			return nil, err
		}
		for _, u := range profiles {
			owners[field(u, "userId")] = u
		}
	}
	return m.updateScores(ctx, "assets", "assetId", assets, func(row bson.M) (float64, float64) {
		id := field(row, "ownerUserId")
		if u, ok := users[id]; ok {
			return scoreAssetOwner(m.cfg, row, u.affinity, u.host)
		}
		return scoreAsset(m.cfg, row, owners[id])
	})
}

func (m maintenance) people(ctx context.Context, ids []string, all bool) (map[string]participantScore, error) {
	var scope bson.M
	if all {
		scope = m.scope
	}
	users, err := scorePeople(ctx, m.db, m.cfg, ids, scope)
	if err != nil || len(users) == 0 {
		return users, err
	}
	var writes []mongo.WriteModel
	for id, u := range users {
		if math.Abs(u.previous-u.affinity) > affinityEpsilon {
			writes = append(writes, mongo.NewUpdateOneModel().SetFilter(bson.M{"userId": id}).SetUpdate(bson.M{"$set": bson.M{"affinity": u.affinity}}))
		}
	}
	if _, err = bulkDerived(ctx, m.db.Collection("users"), writes); err != nil {
		return nil, err
	}
	owners := slices.Collect(maps.Keys(users))
	collection := m.db.Collection("userRates")
	var rates []bson.M
	for batch := range slices.Chunk(owners, 1000) {
		in := bson.M{"$in": batch}
		q := bson.M{"ownerUserId": in}
		if !all {
			q = bson.M{"aggregated": bson.M{"$ne": true}, "$or": bson.A{q, bson.M{"relatedUserId": in}, bson.M{"secondaryRelatedUserId": in}}}
		}
		rows, err := store.Find[bson.M](ctx, collection, q)
		if err != nil {
			return nil, err
		}
		rates = append(rates, rows...)
	}
	if len(rates) > 0 {
		err = m.rates(ctx, rates, owners, all)
	}
	return users, err
}

// All single votes involving a changed user are already present. Fetch only
// the missing directions for pair context or owners outside this workspace.
func missingVotes(ctx context.Context, db *mongo.Database, rates []bson.M, owners []string, all bool) ([]bson.M, error) {
	present := map[string]bool{}
	for _, id := range owners {
		present[id] = true
	}
	missing := map[pairKey]bool{}
	for _, r := range rates {
		owner := field(r, "ownerUserId")
		for _, id := range []string{field(r, "relatedUserId"), field(r, "secondaryRelatedUserId")} {
			if id == "" || owner == "" || owner == id || !all && (present[id] || present[owner]) {
				continue
			}
			if !present[id] {
				missing[pairKey{id, owner}] = true
			}
			if !present[owner] {
				missing[pairKey{owner, id}] = true
			}
		}
	}
	var evidence []bson.M
	for batch := range slices.Chunk(slices.Collect(maps.Keys(missing)), 256) {
		cases := bson.A{}
		for _, k := range batch {
			cases = append(cases, bson.M{"ownerUserId": k.left, "relatedUserId": k.right})
		}
		rows, err := store.Find[bson.M](ctx, db.Collection("userRates"), bson.M{"mode": "single", "aggregated": bson.M{"$ne": true}, "$or": cases})
		if err != nil {
			return nil, err
		}
		evidence = append(evidence, rows...)
	}
	return evidence, nil
}

func rateFields(row bson.M) bson.M {
	return bson.M{"affinityScore": row["affinityScore"], "evidenceConfidence": row["evidenceConfidence"], "scoreReceived": row["scoreReceived"], "mutuallyRated": row["mutuallyRated"]}
}
func (m maintenance) rates(ctx context.Context, rates []bson.M, owners []string, all bool) error {
	before := make([]bson.M, len(rates))
	for i, r := range rates {
		before[i] = rateFields(r)
	}
	evidence, err := missingVotes(ctx, m.db, rates, owners, all)
	if err != nil {
		return err
	}
	if _, err = applyAffinity(ctx, m.db, rates, evidence); err != nil {
		return err
	}
	var writes []mongo.WriteModel
	for i, r := range rates {
		if r["_id"] == nil {
			continue
		}
		next := rateFields(r)
		if maps.EqualFunc(before[i], next, func(x, y any) bool {
			return x == y || math.Abs(number(x, math.NaN())-number(y, math.NaN())) <= affinityEpsilon
		}) {
			continue
		}
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(snapshot(r)).SetUpdate(bson.M{"$set": next}))
	}
	if _, err = bulkDerived(ctx, m.db.Collection("userRates"), writes); err != nil {
		return err
	}
	return recomputeRatingEdges(ctx, m.db, rates)
}

func eventScoreFields() bson.M {
	return bson.M{"sourceId": 1, "creatorUserId": 1, "title": 1, "subtitle": 1, "visibility": 1, "blindMode": 1, "location": 1, "frequency": 1, "creatorCity": 1, "creatorGender": 1, "topics": 1, "subEvents.name": 1, "subEvents.location": 1, "acceptedMembers": 1, "pendingMembers": 1, "capacityTotal": 1, "rating": 1, "startAtIso": 1, "updatedDate": 1, "createdDate": 1, "affinity": 1, "boost": 1}
}

func assetScoreFields() bson.M {
	return bson.M{"assetId": 1, "ownerUserId": 1, "type": 1, "title": 1, "subtitle": 1, "category": 1, "city": 1, "visibility": 1, "details": 1, "routes": 1, "policies.title": 1, "policies.description": 1, "policies.required": 1, "requests.status": 1, "capacityTotal": 1, "quantity": 1, "updatedDate": 1, "createdDate": 1, "affinity": 1, "boost": 1}
}
