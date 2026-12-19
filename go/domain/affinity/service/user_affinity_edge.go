package service

import (
	"cmp"
	"context"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/affinity/api"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
)

// The highest weighted observation sets the base. Other evidence adds 15% of its weight.
type affinityEvidence struct {
	total, weight, highest                    float64
	counts                                    map[string]int32
	rules                                     multipliers
	strongest, strongestContribution, support float64
}

func (a *affinityEvidence) add(row bson.M) {
	score := min(1, max(0, number(row["affinityScore"], 0)))
	confidence := min(1, max(0, number(row["evidenceConfidence"], 1)))
	if score == 0 || confidence == 0 {
		return
	}
	observe := func(key string, fallback float64) {
		weight := a.rules.get(key, fallback) * confidence
		if weight <= 0 {
			return
		}
		base, contribution := score*min(1, weight), score*weight
		if a.counts != nil {
			a.total += contribution
			a.weight += weight
			a.highest = max(a.highest, score)
			a.counts[key+"Count"]++
		}
		if base > a.strongest {
			a.support += a.strongestContribution * 0.15
			a.strongest, a.strongestContribution = base, contribution
		} else {
			a.support += contribution * 0.15
		}
	}
	switch {
	case field(row, "mode") == "pair" && field(row, "socialContext") == "separated-friends":
		observe("pairInsideNetwork", 0.7)
	case field(row, "mode") == "pair":
		observe("pairOutsideNetwork", 0.3)
	case row["mutuallyRated"] == true:
		observe("mutualSingle", 1)
	default:
		observe("singleOneSided", 0)
	}
	if row["met"] == true {
		observe("met", 0.5)
	}
}
func evidenceRules(ctx context.Context, db *mongo.Database, owners []string) (map[string]multipliers, error) {
	users, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": owners}}, options.Find().SetProjection(bson.M{"userId": 1, "workspaceGroupId": 1}))
	if err != nil {
		return nil, err
	}
	spaces, err := platform.WorkspaceBaseIDs(ctx, db)
	if err != nil {
		return nil, err
	}
	keys := map[string]string{}
	for _, u := range users {
		keys[field(u, "userId")] = spaces[field(u, "workspaceGroupId")]
	}
	byKey, byOwner := map[string]multipliers{}, map[string]multipliers{}
	for _, id := range owners {
		key := cmp.Or(keys[id], "default")
		if _, ok := byKey[key]; !ok {
			config, e := scoringConfigForKey(ctx, db, key, bson.M{"evidence": 1})
			if e != nil {
				return nil, e
			}
			byKey[key] = multipliers(object(config["evidence"]))
		}
		byOwner[id] = byKey[key]
	}
	return byOwner, nil
}

func CampaignGraphs(ctx context.Context, db *mongo.Database, ids []string) (map[string]*api.GraphSnapshot, error) {
	graphs := map[string]*api.GraphSnapshot{}
	if len(ids) == 0 {
		return graphs, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("userRates"), bson.M{"campaignId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"campaignId": 1, "ownerUserId": 1, "relatedUserId": 1, "secondaryRelatedUserId": 1, "aggregated": 1, "mode": 1, "socialContext": 1, "affinityScore": 1, "evidenceConfidence": 1, "mutuallyRated": 1, "met": 1}))
	if err != nil || len(rows) == 0 {
		return graphs, err
	}
	var owners []string
	for _, row := range rows {
		owners = append(owners, field(row, "ownerUserId"))
	}
	configs, err := evidenceRules(ctx, db, util.DistinctIDs(owners))
	if err != nil {
		return nil, err
	}
	pairs := map[string]map[pairKey]*affinityEvidence{}
	for _, row := range rows {
		id, owner := field(row, "campaignId"), field(row, "ownerUserId")
		if graphs[id] == nil {
			graphs[id] = &api.GraphSnapshot{}
			pairs[id] = map[pairKey]*affinityEvidence{}
		}
		graph := graphs[id]
		graph.Users = append(graph.Users, owner, field(row, "relatedUserId"))
		if row["aggregated"] == true || !slices.Contains([]string{"single", "pair"}, field(row, "mode")) {
			continue
		}
		pair := ratingPair(row)
		if pair.left == "" {
			continue
		}
		if pairs[id][pair] == nil {
			pairs[id][pair] = &affinityEvidence{rules: configs[owner]}
		}
		pairs[id][pair].add(row)
	}
	for id, graph := range graphs {
		for pair, ev := range pairs[id] {
			weight := min(1, ev.strongest+ev.support)
			if weight > 0 {
				graph.Users = append(graph.Users, pair.left, pair.right)
				graph.Edges = append(graph.Edges, api.Edge{Left: pair.left, Right: pair.right, Weight: weight})
			}
		}
		graph.Users = util.DistinctIDs(graph.Users)
	}
	return graphs, nil
}

func RelevantGraph(ctx context.Context, db *mongo.Database, required []string) (*api.GraphSnapshot, error) {
	rows, err := relevantEdges(ctx, db, required, false)
	if err != nil {
		return nil, err
	}
	graph := &api.GraphSnapshot{Users: slices.Clone(required)}
	for _, row := range rows {
		left, right := field(row, "leftUserId"), field(row, "rightUserId")
		graph.Users = append(graph.Users, left, right)
		if weight := number(row["edgeWeight"], 0); weight > 0 && left != "" && right != "" && left != right {
			graph.Edges = append(graph.Edges, api.Edge{Left: left, Right: right, Weight: weight})
		}
	}
	graph.Users = util.DistinctIDs(graph.Users)
	return graph, nil
}

func relevantEdges(ctx context.Context, db *mongo.Database, required []string, includeScore bool) ([]bson.M, error) {
	filter := bson.M{}
	if len(required) > 0 {
		filter["$or"] = bson.A{bson.M{"leftUserId": bson.M{"$in": required}}, bson.M{"rightUserId": bson.M{"$in": required}}}
	}
	fields := bson.M{"leftUserId": 1, "rightUserId": 1, "edgeWeight": 1}
	if includeScore {
		fields["affinityScore"] = 1
	}
	return store.Find[bson.M](ctx, db.Collection("userAffinityEdges"), filter, options.Find().SetProjection(fields))
}

// ViewerWeights follows EdgeDirectory's fallback for edges without a positive weight.
func ViewerWeights(ctx context.Context, db *mongo.Database, uid string) (map[string]float64, error) {
	rows, err := relevantEdges(ctx, db, []string{uid}, true)
	if err != nil {
		return nil, err
	}
	weights := map[string]float64{}
	for _, row := range rows {
		other := field(row, "leftUserId")
		if other == uid {
			other = field(row, "rightUserId")
		}
		if other == "" || other == uid {
			continue
		}
		w := number(row["edgeWeight"], 0)
		if w <= 0 {
			w = number(row["affinityScore"], 0)
		}
		if w > 0 {
			weights[other] = max(weights[other], min(1, w))
		}
	}
	return weights, nil
}

func recomputeRatingEdges(ctx context.Context, db *mongo.Database, rates []bson.M) error {
	affected := map[pairKey][]bson.M{}
	var keys []pairKey
	for _, r := range rates {
		if r["aggregated"] == true || field(r, "mode") != "single" && field(r, "mode") != "pair" {
			continue
		}
		k := ratingPair(r)
		if _, ok := affected[k]; ok || k.left == "" {
			continue
		}
		affected[k] = nil
		keys = append(keys, k)
	}
	if len(keys) == 0 {
		return nil
	}
	// Read both directions of the exact pairs, including non-campaign votes.
	for chunk := range slices.Chunk(keys, 128) {
		cases := bson.A{}
		for _, p := range chunk {
			for _, k := range []pairKey{p, {p.right, p.left}} {
				cases = append(cases, bson.M{"mode": "single", "ownerUserId": k.left, "relatedUserId": k.right}, bson.M{"mode": "pair", "relatedUserId": k.left, "secondaryRelatedUserId": k.right})
			}
		}
		rows, err := store.Find[bson.M](ctx, db.Collection("userRates"), bson.M{"aggregated": bson.M{"$ne": true}, "$or": cases})
		if err != nil {
			return err
		}
		for _, r := range rows {
			k := ratingPair(r)
			affected[k] = append(affected[k], r)
		}
	}
	return writeRatingEdges(ctx, db, affected)
}

// The synchronous writer already has all votes for each affected pair.
func writeRatingEdges(ctx context.Context, db *mongo.Database, affected map[pairKey][]bson.M) error {
	if len(affected) == 0 {
		return nil
	}
	owners := make([]string, 0, len(affected))
	for k := range affected {
		owners = append(owners, k.left)
	}
	rules, err := evidenceRules(ctx, db, util.DistinctIDs(owners))
	if err != nil {
		return err
	}
	for _, rows := range affected {
		slices.SortStableFunc(rows, func(a, b bson.M) int { return cmp.Compare(field(a, "updatedDate"), field(b, "updatedDate")) })
	}
	summaries, err := campaignProjections(ctx, db, affected)
	if err != nil {
		return err
	}
	now := util.ISO(time.Now())
	writes := make([]mongo.WriteModel, 0, len(affected))
	for k := range affected {
		ev := affinityEvidence{rules: rules[k.left], counts: map[string]int32{}}
		for _, r := range affected[k] {
			if summaries[k] == nil || field(r, "mode") != "single" {
				ev.add(r)
			}
		}
		if r := summaries[k]; r != nil {
			ev.add(r)
		}
		filter := bson.M{"pairKey": k.left + ":" + k.right}
		if ev.weight <= 0 {
			writes = append(writes, mongo.NewDeleteOneModel().SetFilter(filter))
			continue
		}
		summary := bson.M{"totalMultiplier": ev.weight, "strongestAffinityScore": ev.highest}
		for _, name := range []string{"mutualSingleCount", "singleOneSidedCount", "pairOutsideNetworkCount", "pairInsideNetworkCount", "metCount"} {
			summary[name] = ev.counts[name]
		}
		values := bson.M{"leftUserId": k.left, "rightUserId": k.right, "updatedDate": now, "affinityScore": ev.total / ev.weight, "edgeWeight": min(1, ev.strongest+ev.support), "evidence": summary}
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(filter).SetUpdate(bson.M{"$set": values}).SetUpsert(true))
	}
	_, err = db.Collection("userAffinityEdges").BulkWrite(ctx, writes, options.BulkWrite().SetOrdered(false))
	return err
}
