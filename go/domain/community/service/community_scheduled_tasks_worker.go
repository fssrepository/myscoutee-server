package service

import (
	"context"
	"errors"
	"maps"
	"slices"
	"time"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const scheduledCasesRule = "community-scheduled-cases"
const lead = 45 * 24 * time.Hour

type CaseSync func(context.Context, *CaseConversation) error

func WatchScheduledCases(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox, syncChat CaseSync) {
	outbox.Group = groups.BaseIDs[1]
	stream.Watch(changes.Subscription{Name: scheduledCasesRule, Collections: []string{scheduled}, Fields: []string{"baseGroupId", "enabled", "deleted", "nextDueAtIso"}, Run: func(ctx context.Context) (time.Time, error) {
		return RunScheduledCases(ctx, registry, func(change *CaseChange) error {
			if err := syncChat(ctx, &change.Conversation); err != nil {
				return err
			}
			return change.Notify(ctx, registry.DB, scheduledCasesRule, outbox)
		})
	}})
}
func scheduledFilter(due bson.M) bson.M {
	return bson.M{"baseGroupId": groups.BaseIDs[1], "enabled": true, "deleted": bson.M{"$ne": true}, "nextDueAtIso": due}
}
func taskOrder() bson.D { return bson.D{{Key: "nextDueAtIso", Value: 1}, {Key: "_id", Value: 1}} }
func nextWakeup(ctx context.Context, db *mongo.Database) (time.Time, error) {
	row, err := store.One[bson.M](db.Collection(scheduled).FindOne(ctx, scheduledFilter(bson.M{"$ne": nil}), options.FindOne().SetSort(taskOrder()).SetProjection(bson.M{"nextDueAtIso": 1})))
	if err != nil || row == nil {
		return time.Time{}, err
	}
	at := util.ParseExactInstant(text(*row, "nextDueAtIso"))
	if at == nil {
		return time.Time{}, errors.New("invalid scheduled case date")
	}
	due, retry := at.Add(-lead), time.Now().Add(time.Minute)
	if due.After(retry) {
		return due, nil
	}
	return retry, nil
}
func RunScheduledCases(ctx context.Context, registry *jobs.NotificationRuleRegistry, notify func(*CaseChange) error) (time.Time, error) {
	wake, err := nextWakeup(ctx, registry.DB)
	if err != nil || wake.IsZero() {
		return wake, err
	}
	jobsForGroup, err := registry.ConfiguredGroups(ctx, scheduledCasesRule)
	if err != nil {
		return time.Time{}, err
	}
	for _, job := range jobsForGroup {
		if job.Group == nil || *job.Group != groups.BaseIDs[1] {
			continue
		}
		now := time.Now().UTC()
		run, err := job.Begin(ctx, jobs.ScheduledJob, "Creating scheduled cases.", scheduledCasesRule, now)
		if err != nil {
			return time.Time{}, err
		}
		if run == nil {
			continue
		}
		n, err := CreateDue(ctx, registry.DB, now, notify)
		if err != nil {
			_, _ = run.Finish(ctx, 0, "failed", "Unable to create scheduled cases.")
			return time.Time{}, err
		}
		if _, err := run.Finish(ctx, n, "completed", "Scheduled cases processed."); err != nil {
			return time.Time{}, err
		}
	}
	return nextWakeup(ctx, registry.DB)
}

func nextDue(value, frequency string) (string, error) {
	months := map[string]int{"monthly": 1, "quarterly": 3, "yearly": 12}[frequency]
	if months == 0 {
		return "", nil
	}
	at := util.ParseExactInstant(value)
	if at == nil {
		return "", errors.New("invalid scheduled case date")
	}
	// Java clamps the day at month end, including for leap years.
	last := time.Date(at.Year(), at.Month()+time.Month(months)+1, 0, at.Hour(), at.Minute(), at.Second(), at.Nanosecond(), time.UTC)
	return last.AddDate(0, 0, min(at.Day(), last.Day())-last.Day()).Format(taskDate), nil
}

func CreateDue(ctx context.Context, db *mongo.Database, now time.Time, notify func(*CaseChange) error) (int, error) {
	filter := scheduledFilter(bson.M{"$lte": now.UTC().Add(lead).Format(taskDate)})
	due, err := store.Find[bson.M](ctx, db.Collection(scheduled), filter, options.Find().SetSort(taskOrder()).SetLimit(100))
	if err != nil {
		return 0, err
	}
	rosters := map[string]audience{}
	created := 0
	for _, task := range due {
		group := text(task, "communityId")
		roster, ok := rosters[group]
		if !ok {
			roster, err = loadAudience(ctx, db, group)
			if err != nil {
				return 0, err
			}
			rosters[group] = roster
		}
		if group != "" && !roster.active {
			continue
		}
		candidate := scheduledOccurrence(task, roster, now)
		if candidate == nil {
			continue
		}
		change, inserted, err := ensureOccurrence(ctx, db, candidate, roster)
		if err != nil {
			return 0, err
		}
		if inserted {
			created++
		}
		if err := notify(change); err != nil {
			return 0, err
		}
		next, err := nextDue(text(task, "nextDueAtIso"), text(task, "frequency"))
		if err != nil {
			return 0, err
		}
		update := maps.Clone(task)
		update["updatedAtIso"], update["deleted"], update["enabled"] = util.ISO(now), false, next != ""
		if next != "" {
			update["nextDueAtIso"] = next
		}
		if _, status := saveCommunityRecord(ctx, db, scheduled, update, task, roster); status != 200 && status != 409 {
			return 0, errors.New("cannot advance scheduled case")
		}
	}
	return created, nil
}
func scheduledOccurrence(task bson.M, roster audience, now time.Time) bson.M {
	personal := roster.id == ""
	accepted := map[string]bool{}
	ids := []string{}
	if personal {
		accepted[text(task, "ownerAccountId")] = true
	} else {
		for _, m := range roster.accepted {
			uid := text(m, "userId")
			if !accepted[uid] {
				ids = append(ids, uid)
			}
			accepted[uid] = true
		}
	}
	if task["audienceAll"] != true {
		ids = slices.DeleteFunc(accounts.ProfileStrings(task["audienceAccountIds"]), func(id string) bool { return !accepted[id] })
	}
	if len(ids) == 0 {
		return nil
	}
	participants := slices.Clone(ids)
	for _, admin := range roster.admins {
		participants = appendMember(participants, admin)
	}
	states := bson.M{}
	for _, id := range participants {
		if personal {
			states[id] = "accepted"
		} else {
			states[id] = "invited"
		}
	}
	taskID := documentID(task)
	due := text(task, "nextDueAtIso")
	row := caseFields(task, "baseGroupId communityId title description caseType audienceAll")
	row["_id"] = "scheduled-case:" + taskID + ":" + due
	row["scheduledTaskId"], row["dueAtIso"] = taskID, due
	if personal {
		row["ownerAccountId"] = task["ownerAccountId"]
	}
	row["status"], row["memberStates"] = "open", states
	row["createdAtIso"], row["updatedAtIso"] = util.ISO(now), util.ISO(now)
	row["audienceAccountIds"], row["participantAccountIds"], row["attentionAccountIds"] = caseArray(ids), caseArray(participants), caseArray(participants)
	for _, key := range []string{"support", "offers", "recommendations", "boardTasks", "chatAccountIds"} {
		row[key] = bson.A{}
	}
	return row
}
func ensureOccurrence(ctx context.Context, db *mongo.Database, candidate bson.M, roster audience) (*CaseChange, bool, error) {
	c := db.Collection(cases)
	load := func() *mongo.SingleResult { return c.FindOne(ctx, bson.M{"_id": candidate["_id"]}) }
	found := load()
	if errors.Is(found.Err(), mongo.ErrNoDocuments) {
		change, status := persistCase(ctx, db, candidate, nil, roster, "reminder")
		if status == 200 {
			return change, true, nil
		}
		if status != 409 {
			return nil, false, errors.New("cannot create scheduled case")
		}
		found = load()
	}
	existing := &CaseChange{Action: "reminder"}
	if err := found.Decode(&existing.Record); err != nil {
		return nil, false, err
	}
	raw, err := found.Raw()
	if err != nil {
		return nil, false, err
	}
	if err = found.Decode(&existing.Conversation); err != nil {
		return nil, false, err
	}
	return existing, false, FinishCounterChanges(ctx, db, c, existing.Record, "counterState", raw)
}
