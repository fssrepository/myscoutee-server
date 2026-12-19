package service

import (
	"cmp"
	"context"
	"fmt"
	"os"
	"slices"
	"strconv"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	admin "github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const expiryRule = "event-counter-expiry"

type ExpiryResult struct {
	Due, Affected, Updated, FeedbackSources, FeedbackUsers, Meetings int
	Events, Tickets                                                  int64
}

func (s EventScheduler) RunExpiry(ctx context.Context, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox) error {
	var detail string
	return runEventJob(ctx, registry, outbox, eventJob{key: expiryRule, actor: expiryRule, started: "Scanning expired event counters.", failed: "Event counter expiry pass failed.", unit: "admin.jobs.table.affected", detail: func() string { return detail }, execute: func(box jobs.Outbox, run *jobs.JobRun) (int, error) {
		scope, err := eventWorkspaceCriteria(ctx, box.DB, run.Group, box.Routing)
		if err != nil {
			return 0, err
		}
		r, err := s.ExpireCounters(ctx, box.DB, scope, time.Now())
		if err != nil {
			return 0, err
		}
		total := r.Due + r.FeedbackSources + r.Meetings
		detail = "No expired event counters, ticket records, feedback counters, or friendships were due."
		if total > 0 || r.Tickets > 0 {
			detail = fmt.Sprintf("Expired %d event source(s), refreshed %d/%d affected user counter document(s), marked %d event record(s) and %d ticket record(s). Projected feedback counters for %d user(s) across %d event source(s) and friendships for %d event source(s).", r.Due, r.Updated, r.Affected, r.Events, r.Tickets, r.FeedbackUsers, r.FeedbackSources, r.Meetings)
		}
		if r.Due > 0 {
			amount := int64(r.Due)
			telemetry.Record(ctx, registry.Redis, box.Demo, nil, admin.AdminTelemetryEvent{EventKey: "event.counter.expired", Domain: "jobs", EntityID: expiryRule, ActorUserID: expiryRule, Amount: &amount})
		}
		return total, nil
	}})
}
func expiryBoundary(now string) bson.A {
	return bson.A{bson.M{"endAtIso": bson.M{"$lte": now}}, bson.M{"endAtIso": bson.M{"$in": bson.A{nil, ""}}, "startAtIso": bson.M{"$lte": now}}}
}
func (s EventScheduler) ExpireCounters(ctx context.Context, db *mongo.Database, scope bson.M, now time.Time) (ExpiryResult, error) {
	var r ExpiryResult
	batch, e := strconv.ParseInt(os.Getenv("EVENTS_COUNTER_EXPIRY_BATCH_SIZE"), 10, 32)
	if e != nil {
		batch = 200
	}
	batch = max(1, min(1000, batch))
	stamp := util.ISO(now)
	followers, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"workspaceGroupId": scope, "following.nextExpiryAtIso": bson.M{"$ne": nil, "$lte": stamp}}, options.Find().SetProjection(bson.M{"userId": 1}).SetLimit(200))
	if err != nil {
		return r, err
	}
	var viewers []string
	for _, u := range followers {
		viewers = append(viewers, memberText(u, "userId"))
	}
	if len(viewers) > 0 {
		if err := s.Following(ctx, db, viewers); err != nil {
			return r, err
		}
	}
	r.Meetings, err = s.projectCompletedEvents(ctx, db, scope, stamp, batch)
	if err != nil {
		return r, err
	}
	events := db.Collection("events")
	boundary := expiryBoundary(stamp)
	source := bson.M{"$exists": true, "$nin": bson.A{"", nil}}
	due := func(filter bson.M, sort bson.D) ([]bson.M, error) {
		filter["workspaceGroupId"], filter["sourceId"] = scope, source
		return store.Find[bson.M](ctx, events, filter, options.Find().SetLimit(batch).SetSort(sort).SetProjection(bson.M{"sourceId": 1}))
	}
	sources := func(rows []bson.M) []string {
		ids := []string{}
		for _, r := range rows {
			ids = append(ids, memberText(r, "sourceId"))
		}
		return util.DistinctIDs(ids)
	}
	rows, err := due(bson.M{"expired": bson.M{"$ne": true}, "status": "A", "$or": boundary}, bson.D{{Key: "endAtIso", Value: 1}, {Key: "startAtIso", Value: 1}, {Key: "sourceId", Value: 1}})
	if err != nil {
		return r, err
	}
	ids := sources(rows)
	r.Due = len(ids)
	tickets, err := due(bson.M{"expired": bson.M{"$ne": true}, "ticketing": true, "status": bson.M{"$ne": "T"}, "$or": boundary}, bson.D{{Key: "endAtIso", Value: 1}, {Key: "startAtIso", Value: 1}, {Key: "_id", Value: 1}})
	if err != nil {
		return r, err
	}
	feedback, err := due(bson.M{"feedbackCountersProjected": bson.M{"$ne": true}, "generated": bson.M{"$ne": true}, "status": bson.M{"$ne": "T"}, "endAtIso": bson.M{"$lte": util.ISO(now.Add(-2 * time.Hour))}}, bson.D{{Key: "endAtIso", Value: 1}, {Key: "sourceId", Value: 1}})
	if err != nil {
		return r, err
	}
	feedbackIDs := sources(feedback)
	r.FeedbackSources = len(feedbackIDs)
	r.FeedbackUsers, err = s.Feedback(ctx, db, feedbackIDs, now)
	if err != nil {
		return r, err
	}
	mark := func(filter bson.M) (int64, error) {
		filter["workspaceGroupId"], filter["expired"], filter["$or"] = scope, bson.M{"$ne": true}, boundary
		result, err := events.UpdateMany(ctx, filter, bson.M{"$set": bson.M{"expired": true, "updatedDate": stamp, "updatedUser": expiryRule}})
		if err != nil {
			return 0, err
		}
		return result.ModifiedCount, nil
	}
	if len(tickets) > 0 {
		var keys bson.A
		for _, row := range tickets {
			keys = append(keys, row["_id"])
		}
		r.Tickets, err = mark(bson.M{"_id": bson.M{"$in": keys}, "ticketing": true, "status": bson.M{"$ne": "T"}})
		if err != nil {
			return r, err
		}
	}
	if r.Due == 0 {
		return r, nil
	}
	r.Affected, r.Updated, err = refreshExpired(ctx, db, ids, stamp)
	if err != nil {
		return r, err
	}
	r.Events, err = mark(bson.M{"sourceId": bson.M{"$in": ids}})
	return r, err
}

type expiryCounts struct{ active, invited, hosting map[string]bool }

func expiryActive(r bson.M, now string) bool {
	end := cmp.Or(memberText(r, "endAtIso"), memberText(r, "startAtIso"))
	return r != nil && r["expired"] != true && StoredStatus(r) == "A" && (end == "" || end > now)
}
func refreshExpired(ctx context.Context, db *mongo.Database, sources []string, stamp string) (int, int, error) {
	events, members := db.Collection("events"), db.Collection("activityMembers")
	scope := bson.M{"$in": sources}
	rows, err := store.Find[bson.M](ctx, events, bson.M{"sourceId": scope}, options.Find().SetProjection(bson.M{"ownerUserId": 1, "creatorUserId": 1, "admins": 1}))
	if err != nil {
		return 0, 0, err
	}
	var users []string
	for _, row := range rows {
		users = append(users, memberText(row, "ownerUserId"), memberText(row, "creatorUserId"))
		users = append(users, accounts.ProfileStrings(row["admins"])...)
	}
	affected, err := store.Find[bson.M](ctx, members, bson.M{"ownerId": scope, "ownerType": "event"}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil {
		return 0, 0, err
	}
	for _, v := range affected {
		users = append(users, memberText(v, "userId"))
	}
	users = util.DistinctIDs(users)
	if len(users) == 0 {
		return 0, 0, nil
	}
	counts := map[string]expiryCounts{}
	for _, id := range users {
		counts[id] = expiryCounts{map[string]bool{}, map[string]bool{}, map[string]bool{}}
	}
	fields := bson.M{"sourceId": 1, "ownerUserId": 1, "creatorUserId": 1, "admins": 1, "status": 1, "expired": 1, "acceptedMembers": 1, "endAtIso": 1, "startAtIso": 1}
	direct, err := store.Find[bson.M](ctx, events, bson.M{"ownerUserId": bson.M{"$in": users}}, options.Find().SetProjection(fields))
	if err != nil {
		return 0, 0, err
	}
	for _, event := range direct {
		owner, id := memberText(event, "ownerUserId"), memberText(event, "sourceId")
		if id == "" || !expiryActive(event, stamp) {
			continue
		}
		if owner == memberText(event, "creatorUserId") || slices.Contains(accounts.ProfileStrings(event["admins"]), owner) {
			counts[owner].hosting[id] = true
		} else {
			counts[owner].active[id] = true
		}
	}
	memberships, err := store.Find[bson.M](ctx, members, bson.M{"ownerType": "event", "userId": bson.M{"$in": users}}, options.Find().SetProjection(bson.M{"userId": 1, "ownerId": 1, "status": 1, "requestKind": 1, "pendingSource": 1}))
	if err != nil {
		return 0, 0, err
	}
	ids := []string{}
	for _, m := range memberships {
		ids = append(ids, memberText(m, "ownerId"))
	}
	linked, err := store.Find[bson.M](ctx, events, bson.M{"sourceId": bson.M{"$in": util.DistinctIDs(ids)}}, options.Find().SetProjection(fields))
	if err != nil {
		return 0, 0, err
	}
	preferred := map[string]bson.M{}
	for _, e := range linked {
		id := memberText(e, "sourceId")
		old := preferred[id]
		active, was := StoredStatus(e) == "A", StoredStatus(old) == "A"
		if old == nil || active && !was || active == was && max(0, accounts.Count(e["acceptedMembers"])) >= max(0, accounts.Count(old["acceptedMembers"])) {
			preferred[id] = e
		}
	}
	for _, m := range memberships {
		id, owner := memberText(m, "ownerId"), memberText(m, "userId")
		if !expiryActive(preferred[id], stamp) {
			continue
		}
		kind := memberText(m, "requestKind")
		switch memberStatus(m) {
		case "I":
			counts[owner].invited[id] = true
		case "pending":
			if kind == "invite" || kind == "waitlist-invite" || memberText(m, "pendingSource") == "admin" {
				counts[owner].invited[id] = true
			} else {
				counts[owner].active[id] = true
			}
		case "accepted":
			counts[owner].active[id] = true
		}
	}
	writes := make([]mongo.WriteModel, 0, len(users))
	retained := func(key string) bson.M {
		return bson.M{"$max": bson.A{0, bson.M{"$ifNull": bson.A{"$activities.event." + key, 0}}}}
	}
	for id, c := range counts {
		a, i, h := len(c.active), len(c.invited), len(c.hosting)
		all := bson.M{"$add": bson.A{a + i + h, retained("pending"), retained("drafts")}}
		update := bson.M{"activities.invitations": i, "activities.events": a, "activities.hosting": h, "activities.event.active": a, "activities.event.invitations": i, "activities.event.hosting": h, "activities.event.all": all}
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(bson.M{"userId": id}).SetUpdate(bson.A{bson.M{"$set": update}}))
	}
	result, err := db.Collection("users").BulkWrite(ctx, writes, options.BulkWrite().SetOrdered(false))
	if err != nil {
		return 0, 0, err
	}
	return len(users), int(result.ModifiedCount), nil
}
