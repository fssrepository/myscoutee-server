package service

import (
	"cmp"
	"context"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	feedback "github.com/fssrepository/myscoutee-server/go/domain/feedback/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func counterText(m bson.M, key string) string { s, _ := m[key].(string); return strings.TrimSpace(s) }
func eventBucketCounts(user string, documents []bson.M, deleted, suppressed map[string]bool, now time.Time) map[string]int {
	counts := map[string]int{"all": 0, "active": 0, "pending": 0, "invitations": 0, "hosting": 0, "drafts": 0, "trash": 0, "watchlist": 0}
	type choice struct {
		score                    int
		row                      bson.M
		trashed, hosting, active bool
		status                   string
	}
	records := map[string]choice{}
	canonical, overlay := map[string]bool{}, map[string]bool{}
	for _, row := range documents {
		source := counterText(row, "sourceId")
		if source == "" {
			continue
		}
		owner, creator := counterText(row, "ownerUserId"), counterText(row, "creatorUserId")
		admins := accounts.ProfileStrings(row["admins"])
		hosts := func(uid string) bool { return uid != "" && (uid == creator || slices.Contains(admins, uid)) }
		status := events.NormalizedStatus(events.StoredStatus(row))
		trashed := status == "T"
		active := status == "" || status == "A"
		if !trashed && hosts(owner) {
			canonical[source] = true
		}
		if owner == user && trashed && counterText(row, "statusBeforeSuppression") != "" {
			overlay[source] = true
		}
		score := 0
		if user == owner {
			score += 64
		}
		if !trashed {
			score += 16
		}
		if hosts(creator) {
			score += 8
		}
		if active {
			score += 2
		}
		if len(admins) > 0 {
			score++
		}
		if old, ok := records[source]; !ok || score > old.score {
			records[source] = choice{score, row, trashed, hosts(user), active, status}
		}
	}
	for source, c := range records {
		if deleted[source] || suppressed[source] && canonical[source] && overlay[source] || c.trashed && c.hosting {
			counts["trash"]++
			continue
		}
		if c.trashed {
			continue
		}
		row := c.row
		if end := util.ParseExactInstant(cmp.Or(counterText(row, "endAtIso"), counterText(row, "startAtIso"))); end != nil && !end.After(now) {
			continue
		}
		includes := func(key string) bool { return slices.Contains(accounts.ProfileStrings(row[key]), user) }
		review := c.status == "B" || c.status == "UR"
		switch {
		case includes("invitedMemberUserIds"):
			counts["invitations"]++
		case c.hosting:
			counts["hosting"]++
			if !c.active {
				counts["drafts"]++
			}
			if review {
				counts["pending"]++
			}
		case review || includes("pendingRequestMemberUserIds"):
			counts["pending"]++
		case c.active || includes("acceptedMemberUserIds"):
			counts["active"]++
		default:
			continue
		}
		counts["all"]++
	}
	return counts
}

func eventCounts(ctx context.Context, db *mongo.Database, user string) (map[string]int, error) {
	now := time.Now()
	filter := bson.M{"generated": bson.M{"$ne": true}, "sourceId": bson.M{"$exists": true, "$ne": ""}, "$or": bson.A{bson.M{"ownerUserId": user}, bson.M{"admins": user}, bson.M{"acceptedMemberUserIds": user}, bson.M{"invitedMemberUserIds": user, "status": "A"}, bson.M{"pendingRequestMemberUserIds": user}}}
	c := db.Collection("events")
	direct, err := store.Find[bson.M](ctx, c, filter, options.Find().SetProjection(bson.M{"sourceId": 1, "parentEventId": 1}))
	if err != nil {
		return nil, err
	}
	ids := []string{}
	for _, row := range direct {
		ids = append(ids, cmp.Or(counterText(row, "parentEventId"), counterText(row, "sourceId")))
	}
	members, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "event", "userId": user}, options.Find().SetProjection(bson.M{"ownerId": 1, "status": 1, "suppressionRootOwnerId": 1, "statusBeforeSuppression": 1}))
	if err != nil {
		return nil, err
	}
	deleted, suppressed := map[string]bool{}, map[string]bool{}
	for _, m := range members {
		id := counterText(m, "ownerId")
		switch strings.ToLower(counterText(m, "status")) {
		case "deleted", "d":
			deleted[id] = true
		case "suppressed":
			if id != counterText(m, "suppressionRootOwnerId") || counterText(m, "statusBeforeSuppression") == "" {
				continue
			}
			suppressed[id] = true
		default:
			continue
		}
		ids = append(ids, id)
	}
	rows := []bson.M{}
	if ids = util.DistinctIDs(ids); len(ids) > 0 {
		rows, err = store.Find[bson.M](ctx, c, bson.M{"sourceId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"sourceId": 1, "creatorUserId": 1, "ownerUserId": 1, "admins": 1, "status": 1, "statusBeforeSuppression": 1, "startAtIso": 1, "endAtIso": 1, "invitedMemberUserIds": 1, "acceptedMemberUserIds": 1, "pendingRequestMemberUserIds": 1}))
		if err != nil {
			return nil, err
		}
	}
	counts := eventBucketCounts(user, rows, deleted, suppressed, now)
	watched, err := store.Find[bson.M](ctx, db.Collection("eventWatchSubscriptions"), bson.M{"userId": user}, options.Find().SetProjection(bson.M{"eventId": 1}))
	if err != nil {
		return nil, err
	}
	watch := map[string]bool{}
	for _, w := range watched {
		if id := counterText(w, "eventId"); id != "" {
			watch[id] = true
		}
	}
	counts["watchlist"] = len(watch)
	return counts, nil
}

func RefreshEventCounters(ctx context.Context, db *mongo.Database, ids []string) error {
	ids = util.DistinctIDs(ids)
	if len(ids) == 0 {
		return nil
	}
	users := db.Collection("users")
	rows, err := store.Find[bson.M](ctx, users, bson.M{"userId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1, "accountUserId": 1}))
	if err != nil {
		return err
	}
	affected := []string{}
	for _, u := range rows {
		affected = append(affected, counterText(u, "userId"), counterText(u, "accountUserId"))
	}
	for _, user := range util.DistinctIDs(affected) {
		counts, err := eventCounts(ctx, db, user)
		if err != nil {
			return err
		}
		profiles, err := store.Find[bson.M](ctx, users, bson.M{"accountUserId": user}, options.Find().SetProjection(bson.M{"userId": 1}))
		if err != nil {
			return err
		}
		holders := []string{user}
		for _, u := range profiles {
			holders = append(holders, counterText(u, "userId"))
		}
		tickets, err := events.TicketSnapshots(ctx, db, holders)
		if err != nil {
			return err
		}
		fields := bson.M{"activities.invitations": counts["invitations"], "activities.events": counts["active"], "activities.hosting": counts["hosting"], "activities.tickets": len(tickets), "activities.asset.tickets": len(tickets)}
		for key, n := range counts {
			fields["activities.event."+key] = n
		}
		if _, err = users.UpdateOne(ctx, bson.M{"userId": user}, bson.M{"$set": fields}); err != nil {
			return err
		}
	}
	return nil
}

func RefreshEventSourceCounters(ctx context.Context, db *mongo.Database, id string) error {
	events, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": id}, options.Find().SetProjection(bson.M{"ownerUserId": 1, "creatorUserId": 1, "admins": 1}))
	if err != nil {
		return err
	}
	ids := []string{}
	creators := []string{}
	for _, event := range events {
		creators = append(creators, counterText(event, "creatorUserId"))
		ids = append(ids, counterText(event, "ownerUserId"), counterText(event, "creatorUserId"))
		ids = append(ids, accounts.ProfileStrings(event["admins"])...)
	}
	members, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "event", "ownerId": id}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil {
		return err
	}
	for _, member := range members {
		ids = append(ids, counterText(member, "userId"))
	}
	if err = RefreshEventCounters(ctx, db, ids); err != nil {
		return err
	}
	if err := feedback.SyncFeedbackEligibility(ctx, db, []string{id}, time.Now()); err != nil {
		return err
	}
	return RefreshForOrganizers(ctx, db, creators)
}

func StoredEventCounters(ctx context.Context, db *mongo.Database, uid string) (bson.M, error) {
	row, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": uid}, options.FindOne().SetProjection(bson.M{"activities.event": 1})))
	var event bson.M
	if row != nil {
		event = doc(doc((*row)["activities"])["event"])
	}
	return accounts.Counters(event, "all active pending invitations hosting drafts trash watchlist"), err
}

func RefreshAssetCounters(ctx context.Context, db *mongo.Database, owner string) error {
	if owner == "" {
		return nil
	}
	cursor, err := db.Collection("assets").Find(ctx, bson.M{"ownerUserId": owner}, options.Find().SetProjection(bson.M{"type": 1, "status": 1, "requests.status": 1, "requests.requestKind": 1}))
	if err != nil {
		return err
	}
	defer cursor.Close(ctx)
	totals, pending := map[string]int{}, map[string]int{}
	for cursor.Next(ctx) {
		var asset bson.M
		if err = cursor.Decode(&asset); err != nil {
			return err
		}
		switch events.NormalizedStatus(counterText(asset, "status")) {
		case "UR", "B", "D", "I", "T":
			continue
		}
		var kind string
		switch counterText(asset, "type") {
		case "Transport":
			kind = "cars"
		case "Accommodation":
			kind = "accommodation"
		case "Supplies":
			kind = "supplies"
		default:
			continue
		}
		totals[kind]++
		requests, _ := asset["requests"].(bson.A)
		for _, v := range requests {
			row, _ := v.(bson.M)
			if strings.EqualFold(counterText(row, "status"), "pending") && !strings.EqualFold(counterText(row, "requestKind"), "manual") {
				pending[kind]++
			}
		}
	}
	if err = cursor.Err(); err != nil {
		return err
	}
	fields := bson.M{}
	for _, name := range []string{"cars", "accommodation", "supplies"} {
		fields["activities."+name] = totals[name]
		fields["activities.asset."+name] = totals[name]
		fields["activities.asset."+name+"Pending"] = pending[name]
	}
	_, err = db.Collection("users").UpdateOne(ctx, bson.M{"userId": owner}, bson.M{"$set": fields})
	return err
}
