package service

import (
	"context"
	"encoding/json"
	"errors"
	"math"
	"strings"
	"time"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	community "github.com/fssrepository/myscoutee-server/go/domain/community/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const evaluations = "feedbackEvaluations"

var criteria = []string{"quality", "reliability", "communication", "value"}

type EvaluationCommand struct {
	Action   string             `json:"action"`
	Criteria map[string]float64 `json:"criteria"`
	Comment  *string            `json:"comment"`
}

func EvaluationStats(ctx context.Context, db *mongo.Database, provider string) (bson.M, error) {
	match := bson.M{"baseGroupId": groups.BaseIDs[1], "providerAccountId": provider, "status": "feedbacked"}
	fields := bson.M{"_id": nil, "count": bson.M{"$sum": 1}, "average": bson.M{"$avg": "$average"}}
	for _, key := range criteria {
		fields[key] = bson.M{"$avg": "$criteria." + key}
	}
	cur, err := db.Collection(evaluations).Aggregate(ctx, mongo.Pipeline{
		{{Key: "$match", Value: match}}, {{Key: "$group", Value: fields}},
	})
	if err != nil {
		return nil, err
	}
	defer cur.Close(ctx)
	if !cur.Next(ctx) {
		return bson.M{"count": 0, "average": 0, "criteria": bson.M{}}, cur.Err()
	}
	var row bson.M
	if err := cur.Decode(&row); err != nil {
		return nil, err
	}
	values := bson.M{}
	for _, key := range criteria {
		values[key] = row[key]
	}
	return bson.M{"count": row["count"], "average": row["average"], "criteria": values}, nil
}

func evaluationProfiles(ctx context.Context, db *mongo.Database, account string) ([]string, error) {
	rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"workspaceGroupId": groups.BaseIDs[1], "accountUserId": account}, options.Find().SetProjection(bson.M{"userId": 1}))
	ids := []string{}
	for _, u := range rows {
		ids = append(ids, text(u, "userId"))
	}
	return ids, err
}

func evaluationCounter(id, viewer, provider, status string, previous bson.M, ids []string) bson.M {
	rev, _ := previous["revision"].(int64)
	if value, ok := previous["revision"].(int32); ok {
		rev = int64(value)
	}
	rev++
	prior := text(previous, "status")
	source := "feedbackEvaluation-" + util.ReceiptID(id)
	pending := bson.A{}
	add := func(uid string, workspace any, deltas bson.M) {
		pending = append(pending, bson.M{"userId": uid, "workspaceGroupId": workspace, "sourceKey": source, "revision": rev, "deltas": deltas})
	}
	change := func(bucket string) int {
		n := 0
		if status == bucket {
			n++
		}
		if prior == bucket {
			n--
		}
		return n
	}
	buckets := bson.M{"feedbackEvaluation_" + status: change(status)}
	if prior != "" {
		buckets["feedbackEvaluation_"+prior] = change(prior)
	}
	add(viewer, nil, buckets)
	add(provider, nil, bson.M{"feedbackEvaluation_received": change("feedbacked")})
	for _, uid := range ids {
		add(uid, groups.BaseIDs[1], bson.M{"feedback": change("pending")})
	}
	return bson.M{"revision": rev, "status": status, "reviewerProfileIds": ids, "pending": pending}
}

func finishEvaluation(ctx context.Context, db *mongo.Database, result *mongo.SingleResult) (bson.M, error) {
	c := db.Collection(evaluations)
	var row bson.M
	if err := result.Decode(&row); err != nil {
		return nil, err
	}
	if row["counterState"] == nil {
		viewer, provider := text(row, "viewerAccountId"), text(row, "providerAccountId")
		ids, err := evaluationProfiles(ctx, db, viewer)
		if err != nil {
			return nil, err
		}
		state := evaluationCounter(text(row, "_id"), viewer, provider, text(row, "status"), nil, ids)
		result = c.FindOneAndUpdate(ctx, bson.M{"_id": row["_id"], "status": row["status"], "counterState": nil}, bson.M{"$set": bson.M{"counterState": state}}, options.FindOneAndUpdate().SetReturnDocument(options.After))
		if errors.Is(result.Err(), mongo.ErrNoDocuments) {
			result = c.FindOne(ctx, bson.M{"_id": row["_id"]})
		}
		row = nil
		if err := result.Decode(&row); err != nil {
			return nil, err
		}
	}
	raw, err := result.Raw()
	if err != nil {
		return nil, err
	}
	return row, community.FinishCounterChanges(ctx, db, c, row, "counterState", raw)
}

func EvaluationAction(ctx context.Context, db *mongo.Database, actor, id string, cmd EvaluationCommand, outbox notify.NotificationDelivery) int {
	c := db.Collection(evaluations)
	filter := bson.M{"_id": id, "viewerAccountId": actor, "baseGroupId": groups.BaseIDs[1]}
	row, err := finishEvaluation(ctx, db, c.FindOne(ctx, filter))
	if errors.Is(err, mongo.ErrNoDocuments) {
		return 404
	}
	if err != nil {
		return 503
	}
	status := text(row, "status")
	next := ""
	fields := bson.M{}
	switch {
	case cmd.Action == "submit" && status == "pending":
		if len(cmd.Criteria) != len(criteria) || cmd.Comment == nil || util.Length(*cmd.Comment) > 160 {
			return 400
		}
		sum := 0.0
		for _, key := range criteria {
			n := cmd.Criteria[key]
			if n < 1 || n > 10 || math.Trunc(n) != n {
				return 400
			}
			sum += n
		}
		next = "feedbacked"
		fields["criteria"], fields["average"] = cmd.Criteria, sum/float64(len(criteria))
		fields["comment"], fields["submittedAtIso"] = strings.TrimSpace(*cmd.Comment), util.ISO(time.Now())
	case cmd.Action == "remove" && status == "pending":
		next = "removed"
	case cmd.Action == "restore" && status == "removed":
		next = "pending"
	default:
		return 409
	}
	previous, _ := row["counterState"].(bson.M)
	filter["status"], filter["counterState.revision"] = status, previous["revision"]
	provider := text(row, "providerAccountId")
	fields["status"] = next
	fields["counterState"] = evaluationCounter(id, actor, provider, next, previous, accounts.ProfileStrings(previous["reviewerProfileIds"]))
	_, err = finishEvaluation(ctx, db, c.FindOneAndUpdate(ctx, filter, bson.M{"$set": fields}, options.FindOneAndUpdate().SetReturnDocument(options.After)))
	if errors.Is(err, mongo.ErrNoDocuments) {
		return 409
	}
	if err != nil {
		return 503
	}
	if next == "feedbacked" {
		recipients, err := evaluationProfiles(ctx, db, provider)
		if err != nil || notifyEvaluation(ctx, outbox, id, "feedback-evaluation-submitted", recipients, text(row, "caseTitle"), text(row, "caseId")) != nil {
			return 503
		}
	}
	return 200
}

func notifyEvaluation(ctx context.Context, outbox notify.NotificationDelivery, id, kind string, recipients []string, title, caseID string) error {
	if len(recipients) == 0 {
		return nil
	}
	group := groups.BaseIDs[1]
	_, err := outbox.EnqueueOnce(ctx, kind+":"+id, notify.NotificationIntent{Type: kind, EntityType: "feedback-evaluation", EntityID: id, RecipientScope: "participant", RecipientUserIDs: recipients, Title: title, Body: title, ClickURL: "/game?feedback=true&workspaceGroupId=" + group, Tag: "feedback-evaluation:" + id, Payload: map[string]string{"workspaceGroupId": group, "caseId": caseID, "notification_message_key": "notification.kind." + kind + ".message"}})
	return err
}

func WatchEvaluationCounters(stream *changes.Changes, db *mongo.Database) {
	stream.Watch(changes.Subscription{Name: "FeedbackEvaluationCounters", Collections: []string{evaluations}, Fields: []string{"counterState"}, Run: func(ctx context.Context) (time.Time, error) {
		c := db.Collection(evaluations)
		filter := bson.M{"baseGroupId": groups.BaseIDs[1], "$or": bson.A{bson.M{"counterState": nil}, bson.M{"counterState.pending.0": bson.M{"$exists": true}}}}
		rows, err := store.Find[bson.M](ctx, c, filter, options.Find().SetLimit(20).SetProjection(bson.M{"_id": 1}))
		if err != nil {
			return time.Time{}, err
		}
		for _, row := range rows {
			if _, err := finishEvaluation(ctx, db, c.FindOne(ctx, bson.M{"_id": row["_id"]})); err != nil && !errors.Is(err, mongo.ErrNoDocuments) {
				return time.Time{}, err
			}
		}
		if len(rows) > 0 {
			err = c.FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
			if err == nil {
				return time.Now().Add(10 * time.Second), nil
			}
			if !errors.Is(err, mongo.ErrNoDocuments) {
				return time.Time{}, err
			}
		}
		return time.Time{}, nil
	}})
}

// The Java response fills the remainder of an event page with evaluations.
// Evaluation counts are account menu counters, separate from profile counts.
func evaluationWindow(ctx context.Context, db *mongo.Database, profile bson.M, campaign, filter string, offset int64, size int) ([]bson.M, bson.M, int, int) {
	items, counts := []bson.M{}, bson.M{}
	group := text(profile, "workspaceGroupId")
	if strings.TrimSpace(campaign) != "" || group == "" || group == groups.BaseIDs[0] {
		return items, counts, 0, 0
	}
	if group != groups.BaseIDs[1] {
		err := db.Collection("communityGroups").FindOne(ctx, bson.M{"_id": group, "groupType": "community"}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
		if errors.Is(err, mongo.ErrNoDocuments) {
			return items, counts, 0, 0
		}
		if err != nil {
			return nil, nil, 0, 503
		}
	}
	actor, status := community.Actor(ctx, db, profile)
	if status != 0 {
		return nil, nil, 0, status
	}
	query := bson.M{"baseGroupId": groups.BaseIDs[1], "viewerAccountId": actor, "status": filter}
	if filter == "own-events" {
		filter = "received"
		query = bson.M{"baseGroupId": groups.BaseIDs[1], "providerAccountId": actor, "status": "feedbacked"}
	}
	var rows []bson.M
	if size > 0 {
		opts := options.Find().SetSort(bson.D{{Key: "createdAtIso", Value: -1}, {Key: "_id", Value: 1}}).SetSkip(offset).SetLimit(int64(size)).SetProjection(bson.M{"counterState": 0})
		var err error
		rows, err = store.Find[bson.M](ctx, db.Collection(evaluations), query, opts)
		if err != nil {
			return nil, nil, 0, 503
		}
	}
	ids := []string{actor}
	services := []string{}
	for _, row := range rows {
		ids = append(ids, text(row, "viewerAccountId"), text(row, "providerAccountId"))
		services = append(services, text(row, "serviceId"))
	}
	users, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": util.DistinctIDs(ids)}}, options.Find().SetProjection(bson.M{"userId": 1, "name": 1, "menuCounters": 1}))
	if err != nil {
		return nil, nil, 0, 503
	}
	names := map[string]string{}
	var menu bson.M
	for _, u := range users {
		uid := text(u, "userId")
		names[uid], _ = u["name"].(string)
		if uid == actor {
			menu, _ = u["menuCounters"].(bson.M)
		}
	}
	for _, key := range []string{"pending", "feedbacked", "removed", "received"} {
		counts[key] = accounts.Count(menu["feedbackEvaluation_"+key])
	}
	offerings, err := community.VisibleOfferingMetadata(ctx, db, actor, util.DistinctIDs(services))
	if err != nil {
		return nil, nil, 0, 503
	}
	for _, row := range rows {
		data := bson.M{"id": row["_id"]}
		for _, k := range []string{"baseGroupId", "caseId", "caseTitle", "serviceId", "providerAccountId", "viewerAccountId", "status", "criteria", "average", "comment", "createdAtIso", "submittedAtIso"} {
			data[k] = row[k]
		}
		offer := offerings[text(row, "serviceId")]
		var image any
		if imgs, _ := offer["imageUrls"].(bson.A); len(imgs) > 0 {
			image = imgs[0]
		}
		items = append(items, bson.M{"feedback": data, "providerName": names[text(row, "providerAccountId")], "reviewerName": names[text(row, "viewerAccountId")], "serviceTitle": offer["title"], "serviceImageUrl": image})
	}
	return items, counts, counts[filter].(int), 0
}

// Use the membership at closure, even when a delayed task runs after a change.
func PrepareSnapshot(ctx context.Context, db *mongo.Database, snapshot string, outbox notify.NotificationDelivery) (int, error) {
	var closed community.CaseConversation
	if err := json.Unmarshal([]byte(snapshot), &closed); err != nil {
		return 0, err
	}
	if closed.ID == "" || closed.Base != groups.BaseIDs[1] {
		return 0, errors.New("invalid closed community case")
	}
	active := map[string]bool{}
	reviewers := []string{}
	for _, id := range closed.Participants {
		accepted, regular := closed.Participation(id)
		if accepted {
			active[id] = true
		}
		if regular {
			reviewers = append(reviewers, id)
		}
	}
	if len(reviewers) == 0 {
		return 0, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"workspaceGroupId": closed.Base, "accountUserId": bson.M{"$in": reviewers}}, options.Find().SetProjection(bson.M{"userId": 1, "accountUserId": 1}))
	if err != nil {
		return 0, err
	}
	profiles := map[string][]string{}
	for _, u := range rows {
		key := text(u, "accountUserId")
		profiles[key] = append(profiles[key], text(u, "userId"))
	}
	c := db.Collection(evaluations)
	count := 0
	for _, provider := range closed.Support {
		if provider.Status != "accepted" || !active[provider.Account] {
			continue
		}
		for _, viewer := range reviewers {
			if viewer == provider.Account {
				continue
			}
			id := util.NameUUID(closed.ID + "\x00" + provider.Account + "\x00" + viewer)
			ids := profiles[viewer]
			if ids == nil {
				ids = []string{}
			}
			fields := bson.M{"baseGroupId": closed.Base, "caseId": closed.ID, "caseTitle": closed.Title, "serviceId": provider.Service, "providerAccountId": provider.Account, "viewerAccountId": viewer, "status": "pending", "criteria": bson.M{}, "comment": "", "createdAtIso": closed.Updated, "counterState": evaluationCounter(id, viewer, provider.Account, "pending", nil, ids)}
			filter := bson.M{"_id": id}
			result, err := c.UpdateOne(ctx, filter, bson.M{"$setOnInsert": fields}, options.UpdateOne().SetUpsert(true))
			if err != nil {
				return count, err
			}
			if result.UpsertedCount > 0 {
				count++
			}
			if _, err := finishEvaluation(ctx, db, c.FindOne(ctx, filter)); err != nil {
				return count, err
			}
			if err := notifyEvaluation(ctx, outbox, id, "feedback-evaluation-ready", ids, closed.Title, closed.ID); err != nil {
				return count, err
			}
		}
	}
	return count, nil
}
