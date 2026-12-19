package service

import (
	"context"
	"errors"
	"maps"
	"slices"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

const (
	scheduled     = "communityScheduledTasks"
	cases         = "serviceCases"
	announcements = "communityAnnouncements"
)

func text(m bson.M, k string) string { s, _ := m[k].(string); return s }
func revision(m bson.M) int64 {
	switch n := m["revision"].(type) {
	case int64:
		return n
	case int32:
		return int64(n)
	}
	return 0
}

type audience struct {
	name     string
	active   bool
	id       string
	admins   []string
	accepted []bson.M
}

func loadAudience(ctx context.Context, db *mongo.Database, id string) (audience, error) {
	a := audience{id: id, admins: []string{}}
	if id == "" {
		return a, nil
	}
	c := db.Collection("communityGroups")
	active, err := store.One[bson.M](c.FindOne(ctx, bson.M{"_id": store.MongoID(id), "groupType": "community", "lifecycleStatus": bson.M{"$nin": bson.A{"deleted", "under-review"}}}, options.FindOne().SetProjection(bson.M{"name": 1})))
	if err != nil || active == nil {
		return a, err
	}
	a.active = true
	a.name = text(*active, "name")
	a.accepted, err = store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "community", "ownerId": id, "status": "accepted"}, options.Find().SetProjection(bson.M{"userId": 1, "role": 1, "votingEligible": 1}))
	for _, m := range a.accepted {
		if m["role"] == "Admin" {
			a.admins = append(a.admins, text(m, "userId"))
		}
	}
	return a, err
}

type contribution struct {
	bucket    string
	visible   map[string]bool
	eligible  map[string]bool
	admins    []string
	workspace *string
	expires   any
}

func (a audience) contribution(ctx context.Context, db *mongo.Database, collection string, row bson.M) (contribution, error) {
	c := contribution{visible: map[string]bool{}, eligible: map[string]bool{}, admins: []string{}}
	switch collection {
	case scheduled:
		c.bucket = "communityTask_paused"
		if row["deleted"] == true {
			c.bucket = "communityTask_trash"
		} else if row["enabled"] == true {
			c.bucket = "communityTask_active"
		}
		if row["communityId"] == nil {
			c.visible[text(row, "ownerAccountId")] = true
		} else if !slices.Contains(groups.BaseIDs, a.id) {
			allowed := accounts.ProfileStrings(row["audienceAccountIds"])
			for _, m := range a.accepted {
				uid := text(m, "userId")
				if m["role"] == "Admin" || row["audienceAll"] == true || slices.Contains(allowed, uid) {
					c.visible[uid] = true
				}
			}
		}
	case cases:
		c.bucket = strings.ReplaceAll("communityCase_"+text(row, "status")+"__"+text(row, "caseType"), "-", "_")
		if !slices.Contains(groups.BaseIDs, a.id) {
			c.admins = a.admins
		}
		for _, ids := range [][]string{accounts.ProfileStrings(row["participantAccountIds"]), c.admins} {
			for _, id := range ids {
				c.visible[id] = true
			}
		}
	case announcements:
		return a.voteContribution(ctx, db, row)
	}
	return c, nil
}

func active(bucket string) int {
	if bucket == "" || strings.HasPrefix(bucket, "communityCase_trash__") {
		return 0
	}
	return 1
}
func (c contribution) state(collection string, row, previous bson.M) bson.M {
	before, _ := previous["recipients"].(bson.M)
	recipients := maps.Clone(before)
	if recipients == nil {
		recipients = bson.M{}
	}
	affected := maps.Clone(c.visible)
	for uid := range before {
		affected[uid] = true
	}
	pending := bson.A{}
	source := map[string]string{cases: "case-", scheduled: "scheduled-", announcements: "vote-"}[collection] + util.ReceiptID(text(row, "_id"))
	for uid := range affected {
		old, _ := before[uid].(bson.M)
		prior, next := text(old, "bucket"), ""
		if c.visible[uid] {
			next = c.bucket
		}
		delta := bson.M{}
		if prior != next {
			if prior != "" {
				delta[prior] = -1
			}
			if next != "" {
				delta[next] = 1
			}
			if collection == cases {
				delta["communityCases"] = active(next) - active(prior)
			}
		}
		if c.eligible[uid] != (old["eligible"] == true) {
			if c.eligible[uid] {
				delta["votes"] = 1
			} else {
				delta["votes"] = -1
			}
		}
		if len(delta) == 0 {
			continue
		}
		rev := revision(old) + 1
		change := bson.M{"userId": uid, "revision": rev, "sourceKey": source, "deltas": delta}
		if c.workspace != nil {
			change["workspaceGroupId"] = *c.workspace
		}
		pending = append(pending, change)
		entry := bson.M{"revision": rev}
		if next != "" {
			entry["bucket"] = next
		}
		if collection == announcements {
			entry["eligible"] = c.eligible[uid]
		}
		recipients[uid] = entry
	}
	state := bson.M{"pending": pending, "recipients": recipients}
	switch collection {
	case announcements:
		if len(pending) == 0 && previous != nil && previous["sourceVersion"] == row["version"] && previous["expiresAtIso"] == c.expires {
			return nil
		}
		state["sourceVersion"] = row["version"]
		if c.expires != nil {
			state["expiresAtIso"] = c.expires
		}
	default:
		oldAdmins := accounts.ProfileStrings(previous["admins"])
		slices.Sort(oldAdmins)
		nextAdmins := slices.Clone(c.admins)
		slices.Sort(nextAdmins)
		if previous != nil && len(pending) == 0 && slices.Equal(oldAdmins, nextAdmins) {
			return nil
		}
		state["admins"] = c.admins
	}
	return state
}

func FinishCounterChanges(ctx context.Context, db *mongo.Database, c *mongo.Collection, row bson.M, field string, raw bson.Raw) error {
	state, _ := row[field].(bson.M)
	pending, _ := state["pending"].(bson.A)
	if len(pending) == 0 {
		return nil
	}
	for _, item := range pending {
		change, _ := item.(bson.M)
		delta, _ := change["deltas"].(bson.M)
		var workspace *string
		if id, ok := change["workspaceGroupId"].(string); ok {
			workspace = &id
		}
		if err := repository.ApplyMenuChange(ctx, db, text(change, "userId"), workspace, text(change, "sourceKey"), revision(change), delta); err != nil {
			return err
		}
	}
	// Preserve the stored BSON field order when matching the exact pending batch.
	filter := bson.M{"_id": raw.Lookup("_id"), field + ".pending": raw.Lookup(field, "pending")}
	_, err := c.UpdateOne(ctx, filter, bson.M{"$set": bson.M{field + ".pending": bson.A{}}})
	return err
}

func syncContributions(ctx context.Context, db *mongo.Database, collection string, cur *mongo.Cursor, members *audience) error {
	var row bson.M
	if err := cur.Decode(&row); err != nil {
		return err
	}
	return syncContributionRecord(ctx, db, collection, row, cur.Current, members)
}
func syncContributionRecord(ctx context.Context, db *mongo.Database, collection string, row bson.M, raw bson.Raw, members *audience) error {
	c := db.Collection(collection)
	field := "counterState"
	if collection == announcements {
		field = "voteCounters"
	}
	for attempt := 0; attempt < 8; attempt++ {
		previous, _ := row[field].(bson.M)
		if err := FinishCounterChanges(ctx, db, c, row, field, raw); err != nil {
			return err
		}
		if members == nil && previous != nil && collection != announcements {
			return nil
		}
		var a audience
		var err error
		if members != nil {
			a = *members
		} else {
			a, err = loadAudience(ctx, db, text(row, "communityId"))
			if err != nil {
				return err
			}
		}
		projection, err := a.contribution(ctx, db, collection, row)
		if err != nil {
			return err
		}
		state := projection.state(collection, row, previous)
		if state == nil {
			return nil
		}
		filter := bson.M{"_id": raw.Lookup("_id"), "version": row["version"]}
		update := bson.M{"$set": bson.M{field: state}}
		if collection == announcements {
			filter[field+".recipients"] = nil
			if v := raw.Lookup(field, "recipients"); v.Type != 0 {
				filter[field+".recipients"] = v
			}
		} else {
			update["$inc"] = bson.M{"version": int64(1)}
		}
		changed := c.FindOneAndUpdate(ctx, filter, update, options.FindOneAndUpdate().SetReturnDocument(options.After))
		if changed.Err() == mongo.ErrNoDocuments {
			saved := c.FindOne(ctx, bson.M{"_id": raw.Lookup("_id")})
			if saved.Err() == mongo.ErrNoDocuments {
				return nil
			}
			row = nil
			if err := saved.Decode(&row); err != nil {
				return err
			}
			raw, err = saved.Raw()
			if err != nil {
				return err
			}
			continue
		}
		row = nil
		if err := changed.Decode(&row); err != nil {
			return err
		}
		raw, err = changed.Raw()
		if err != nil {
			return err
		}
		return FinishCounterChanges(ctx, db, c, row, field, raw)
	}
	return errors.New("concurrent community counter changes")
}

func GroupAdminsChanged(ctx context.Context, db *mongo.Database, id string) error {
	a, err := loadAudience(ctx, db, id)
	if err != nil {
		return err
	}
	for _, collection := range []string{scheduled, cases, announcements} {
		filter := bson.M{"communityId": id}
		if collection == cases {
			filter["baseGroupId"] = groups.BaseIDs[1]
		}
		cursor, err := db.Collection(collection).Find(ctx, filter, options.Find().SetBatchSize(50).SetSort(bson.M{"_id": 1}))
		if err != nil {
			return err
		}
		for cursor.Next(ctx) {
			if err := syncContributions(ctx, db, collection, cursor, &a); err != nil {
				cursor.Close(ctx)
				return err
			}
		}
		cursor.Close(ctx)
		if err := cursor.Err(); err != nil {
			return err
		}
	}
	return nil
}

func WatchCommunityCounters(stream *changes.Changes, db *mongo.Database) {
	for collection, name := range map[string]string{scheduled: "CommunityTaskCounterWork", cases: "CommunityCaseCounterWork", announcements: "CommunityVoteCounters"} {
		fields := []string{"counterState"}
		if collection == announcements {
			fields = []string{"status", "voting", "deadlineIso", "closedAtIso", "ballots", "voteCounters"}
		}
		stream.Watch(changes.Subscription{Name: name, Collections: []string{collection}, Fields: fields, Run: func(ctx context.Context) (time.Time, error) { return recoverCounters(ctx, db, collection) }})
	}
}

func recoverCounters(ctx context.Context, db *mongo.Database, collection string) (time.Time, error) {
	c := db.Collection(collection)
	filter := bson.M{"baseGroupId": groups.BaseIDs[1], "$or": bson.A{bson.M{"counterState": nil}, bson.M{"counterState.pending.0": bson.M{"$exists": true}}}}
	if collection == announcements {
		filter = bson.M{"$or": bson.A{bson.M{"voteCounters": nil}, bson.M{"voteCounters.pending.0": bson.M{"$exists": true}}, bson.M{"voteCounters.expiresAtIso": bson.M{"$ne": nil, "$lte": util.ISO(time.Now())}}, bson.M{"$expr": bson.M{"$ne": bson.A{"$voteCounters.sourceVersion", "$version"}}}}}
	}
	cursor, err := c.Find(ctx, filter, options.Find().SetLimit(20))
	if err != nil {
		return time.Time{}, err
	}
	defer cursor.Close(ctx)
	count := 0
	for cursor.Next(ctx) {
		count++
		if err := syncContributions(ctx, db, collection, cursor, nil); err != nil {
			if collection != cases {
				return time.Time{}, err
			}
			count = 20
		}
	}
	if err := cursor.Err(); err != nil {
		return time.Time{}, err
	}
	if count >= 20 {
		return time.Now().Add(10 * time.Second), nil
	}
	if collection == announcements {
		next, err := store.One[bson.M](c.FindOne(ctx, bson.M{"voteCounters.expiresAtIso": bson.M{"$ne": nil}}, options.FindOne().SetProjection(bson.M{"voteCounters.expiresAtIso": 1}).SetSort(bson.M{"voteCounters.expiresAtIso": 1})))
		if err != nil {
			return time.Time{}, err
		}
		if next != nil {
			state, _ := (*next)["voteCounters"].(bson.M)
			if expiry := util.ParseExactInstant(text(state, "expiresAtIso")); expiry != nil {
				return *expiry, nil
			}
		}
	}
	return time.Time{}, nil
}

// Keep the pending counter changes in the same versioned write as their source.
func saveCommunityRecord(ctx context.Context, db *mongo.Database, collection string, row, old bson.M, roster audience) (bson.Raw, int) {
	c := db.Collection(collection)
	previous, _ := old["counterState"].(bson.M)
	filter := bson.M{"_id": store.MongoID(documentID(row)), "version": old["version"]}
	if pending, _ := previous["pending"].(bson.A); len(pending) > 0 {
		raw, err := c.FindOne(ctx, filter).Raw()
		if errors.Is(err, mongo.ErrNoDocuments) {
			return nil, 409
		}
		if err != nil || FinishCounterChanges(ctx, db, c, old, "counterState", raw) != nil {
			return nil, 503
		}
	}
	projection, err := roster.contribution(ctx, db, collection, row)
	if err != nil {
		return nil, 503
	}
	state := projection.state(collection, row, previous)
	if state == nil {
		state = maps.Clone(previous)
		state["pending"] = bson.A{}
	}
	row["counterState"] = state
	var version int64
	if old != nil {
		switch n := old["version"].(type) {
		case int32:
			version = int64(n) + 1
		case int64:
			version = n + 1
		default:
			return nil, 409
		}
	}
	row["version"] = version
	stored := maps.Clone(row)
	stored["_id"] = filter["_id"]
	raw, err := bson.Marshal(stored)
	if err != nil {
		return nil, 503
	}
	if old == nil {
		_, err = c.InsertOne(ctx, bson.Raw(raw))
	} else {
		var result *mongo.UpdateResult
		result, err = c.ReplaceOne(ctx, filter, bson.Raw(raw))
		if err == nil && result.MatchedCount != 1 {
			return nil, 409
		}
	}
	if mongo.IsDuplicateKeyError(err) {
		return nil, 409
	}
	if err != nil || FinishCounterChanges(ctx, db, c, row, "counterState", raw) != nil {
		return nil, 503
	}
	state["pending"] = bson.A{}
	return raw, 200
}
