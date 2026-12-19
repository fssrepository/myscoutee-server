package service

import (
	"cmp"
	"context"
	"crypto/sha256"
	"errors"
	"fmt"
	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	"os"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	admin "github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/api"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

type EventScheduler struct {
	Meetings       func(context.Context, *mongo.Database, string, string, string, [][]string) error
	Following      func(context.Context, *mongo.Database, []string) error
	Feedback       func(context.Context, *mongo.Database, []string, time.Time) (int, error)
	MembersChanged func(context.Context, *mongo.Database, string, string) error
	Graph          func(context.Context, *mongo.Database, []string) (*affinity.GraphSnapshot, error)
	Campaigns      func(context.Context, *mongo.Database, []string) (map[string]*affinity.GraphSnapshot, error)
	Refresh        func(context.Context, *mongo.Database, []string) error
}

func EnsurePlanIndex(ctx context.Context, db *mongo.Database) error {
	_, err := db.Collection("schedulerPlanMarkers").Indexes().CreateOne(ctx, mongo.IndexModel{Keys: bson.D{{Key: "syncKey", Value: 1}}, Options: options.Index().SetName("scheduler_plan_marker_sync_key").SetSparse(true).SetUnique(true)})
	return err
}

func userFingerprint(sortedIDs []string) string {
	if len(sortedIDs) == 0 {
		return ""
	}
	return fmt.Sprintf("%x", sha256.Sum256([]byte(strings.Join(sortedIDs, "|"))))
}

func planMarkerKey(wrapper, action, owner, scope string) string {
	return strings.Join([]string{"scheduler", wrapper, action, owner, scope}, ":")
}

func recordPlanMarker(ctx context.Context, db *mongo.Database, wrapper, action, owner, scope string, ids []string) error {
	users := util.DistinctIDs(ids)
	slices.SortFunc(users, algorithm.CompareIDs)
	key := planMarkerKey(wrapper, action, owner, scope)
	fingerprint := userFingerprint(users)
	markers := db.Collection("schedulerPlanMarkers")
	filter := bson.M{"syncKey": key}
	var previous bson.M
	err := markers.FindOne(ctx, filter).Decode(&previous)
	if err != nil && err != mongo.ErrNoDocuments {
		return err
	}
	if previous["fingerprint"] == fingerprint && slices.Equal(accounts.ProfileStrings(previous["userIds"]), users) {
		return nil
	}
	fields := bson.M{"wrapperType": wrapper, "actionType": action, "ownerId": owner, "scopeId": scope, "fingerprint": fingerprint, "userIds": users, "updatedDate": util.ISO(time.Now()), "updatedUser": "scheduler"}
	_, err = markers.UpdateOne(ctx, filter, bson.M{"$set": fields}, options.UpdateOne().SetUpsert(true))
	return err
}

type priorityEvent struct {
	event  bson.M
	locked []string
	spots  int
}

func schedulerEvents(ctx context.Context, db *mongo.Database, filter bson.M, stages bool) ([]bson.M, error) {
	fields := bson.M{"sourceId": 1, "creatorUserId": 1, "workspaceGroupId": 1, "status": 1, "acceptedMembers": 1, "campaignId": 1, "autoInviter": 1, "capacityTotal": 1, "title": 1, "imageUrl": 1, "location": 1, "updatedDate": 1, "createdDate": 1, "startAtIso": 1, "admins": 1, "pricing": 1}
	if stages {
		for _, k := range []string{"mode", "mingleConfiguration", "subEvents", "subEventDefinitions", "subEventsEnabled", "endAtIso", "capacityMin", "capacityMax", "timeframe", "creatorName", "creatorGender", "creatorCity", "creatorInitials", "distanceKm", "locationCoordinates", "locationGeo", "parentEventId", "generated", "slotTemplateId", "eventType"} {
			fields[k] = 1
		}
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), filter, options.Find().SetProjection(fields))
	if err != nil {
		return nil, err
	}
	selected := map[string]int{}
	canonical := []bson.M{}
	for _, event := range rows {
		id := memberText(event, "sourceId")
		if id == "" {
			continue
		}
		i, exists := selected[id]
		if !exists {
			selected[id] = len(canonical)
			canonical = append(canonical, event)
			continue
		}
		current := canonical[i]
		active, wasActive := StoredStatus(event) == "A", StoredStatus(current) == "A"
		if active && !wasActive || active == wasActive && max(0, accounts.Count(event["acceptedMembers"])) >= max(0, accounts.Count(current["acceptedMembers"])) {
			canonical[i] = event
		}
	}
	return canonical, nil
}

// Pending invitations reserve seats. Pending requests only exclude their owners from selection.
func prioritySnapshot(ctx context.Context, db *mongo.Database, event bson.M) (priorityEvent, error) {
	id := memberText(event, "sourceId")
	snapshot, err := JoinSnapshot(ctx, db, id)
	if err != nil {
		return priorityEvent{}, err
	}
	accepted, _ := snapshot["acceptedMemberUserIds"].([]string)
	pending, _ := snapshot["pendingMemberUserIds"].([]string)
	invited, _ := snapshot["invitedMemberUserIds"].([]string)
	spots := accounts.Count(event["capacityTotal"]) - len(accepted)
	for _, uid := range invited {
		if !slices.Contains(accepted, uid) {
			spots--
		}
	}
	locked := append([]string{memberText(event, "creatorUserId")}, accepted...)
	locked = append(locked, pending...)
	return priorityEvent{event: event, locked: util.DistinctIDs(locked), spots: max(0, spots)}, nil
}

func (s EventScheduler) GeneratePriorityPlans(ctx context.Context, outbox jobs.Outbox, client redis.Client, filter bson.M) (int, int) {
	db := outbox.DB
	events, err := schedulerEvents(ctx, db, filter, false)
	if err != nil {
		return 0, 503
	}
	if len(events) == 0 {
		return 0, 200
	}
	spaces := []string{}
	for _, e := range events {
		spaces = append(spaces, memberText(e, "workspaceGroupId"))
	}
	directory, err := outbox.Routing.Workspaces(ctx, db, util.DistinctIDs(spaces))
	if err != nil {
		return 0, 503
	}
	plans := []priorityEvent{}
	var required, ids, campaigns []string
	for _, event := range events {
		space := memberText(event, "workspaceGroupId")
		if space != groups.BaseIDs[1] && directory[space].BaseID == groups.BaseIDs[1] || event["autoInviter"] != true || StoredStatus(event) != "A" {
			continue
		}
		plan, err := prioritySnapshot(ctx, db, event)
		if err != nil {
			return 0, 503
		}
		required = append(required, plan.locked...)
		if plan.spots == 0 {
			continue
		}
		plans = append(plans, plan)
		ids = append(ids, memberText(event, "sourceId"))
		campaigns = append(campaigns, memberText(event, "campaignId"))
	}
	if len(plans) == 0 {
		return 0, 200
	}
	excluded, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "event", "ownerId": bson.M{"$in": ids}, "status": "disqualified"}, options.Find().SetProjection(bson.M{"ownerId": 1, "userId": 1}))
	if err != nil {
		return 0, 503
	}
	disqualified := map[string][]string{}
	for _, m := range excluded {
		id := memberText(m, "ownerId")
		disqualified[id] = append(disqualified[id], memberText(m, "userId"))
	}
	graphs, err := s.Campaigns(ctx, db, util.DistinctIDs(campaigns))
	if err != nil {
		return 0, 503
	}
	graphs[""], err = s.Graph(ctx, db, util.DistinctIDs(required))
	if err != nil {
		return 0, 503
	}
	var users []string
	planners := map[string]algorithm.StableGroupPlanner{}
	for key, graph := range graphs {
		planners[key] = algorithm.NewPlanner(graph)
		users = append(users, graph.Users...)
	}
	users = util.DistinctIDs(users)
	if len(users) == 0 {
		return 0, 200
	}
	profiles, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": users}}, options.Find().SetProjection(bson.M{"userId": 1, "workspaceGroupId": 1, "profileStatus": 1, "status": 1}))
	if err != nil {
		return 0, 503
	}
	byID := map[string]bson.M{}
	for _, u := range profiles {
		byID[memberText(u, "userId")] = u
	}
	total := 0
	for _, plan := range plans {
		event := plan.event
		campaign := memberText(event, "campaignId")
		planner := planners[campaign]
		if len(planner) == 0 {
			continue
		}
		id, creator := memberText(event, "sourceId"), memberText(event, "creatorUserId")
		candidates := []string{}
		for uid := range planner {
			u := byID[uid]
			if u != nil && u["workspaceGroupId"] == event["workspaceGroupId"] && !slices.Contains([]string{"inactive", "blocked", "deleted"}, memberText(u, "profileStatus")) {
				candidates = append(candidates, uid)
			}
		}
		slices.SortFunc(candidates, algorithm.CompareIDs)
		invited := planner.PlanInviteBatch(candidates, append(plan.locked, disqualified[id]...), plan.spots)
		if len(invited) == 0 {
			continue
		}
		allowed, err := access.EventMemberAllowed(ctx, db, "event.member.invite", id, byID[creator])
		if err != nil {
			return total, 503
		}
		if !allowed {
			continue
		}
		result, code := persistEventInvites(ctx, db, creator, id, invited, event)
		if code != 200 {
			return total, code
		}
		if len(result.Invited) == 0 {
			continue
		}
		amount := int64(len(result.Invited))
		telemetry.Record(ctx, client, outbox.Demo, nil, admin.AdminTelemetryEvent{EventKey: "event.member.invited", Domain: "events", EntityID: id, ActorUserID: creator, Amount: &amount})
		if s.Refresh(ctx, db, result.Invited) != nil || recordPlanMarker(ctx, db, "priority", "invite-batch", id, id, result.Invited) != nil || NotifyInvitees(ctx, outbox, event, result.Invited, creator) != nil {
			return total, 503
		}
		total += len(result.Invited)
	}
	return total, 200
}

const inviteRule = "event-auto-inviter"
const RandomRule = "event-random-groups"

type eventJob struct {
	actor                                 string
	detail                                func() string
	key, started, completed, failed, unit string
	execute                               func(jobs.Outbox, *jobs.JobRun) (int, error)
}

func watchEventJob(stream *changes.Changes, key, delayEnv string, execute func(context.Context) error) {
	delay, err := strconv.ParseInt(os.Getenv(delayEnv), 10, 64)
	if err != nil || delay <= 0 {
		delay = 60000
	}
	stream.Watch(changes.Subscription{Name: key, Collections: []string{"notificationRuleConfigs"}, Fields: []string{"enabled", "timing", "scheduleSlots", "parameters"}, Run: func(ctx context.Context) (time.Time, error) {
		err := execute(ctx)
		return time.Now().Add(time.Duration(delay) * time.Millisecond), err
	}})
}

func (s EventScheduler) WatchInvitations(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox) {
	if enabled, err := strconv.ParseBool(os.Getenv("EVENTS_WAITLIST_INVITER_ENABLED")); err == nil && !enabled {
		return
	}
	watchEventJob(stream, inviteRule, "EVENTS_WAITLIST_INVITER_CHECK_DELAY_MS", func(ctx context.Context) error { return s.RunInvitations(ctx, registry, outbox) })
}

func (s EventScheduler) WatchGroups(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox, syncChat RoomChatSync) {
	watchEventJob(stream, RandomRule, "EVENTS_SCHEDULER_CHECK_DELAY_MS", func(ctx context.Context) error {
		return errors.Join(s.RunTournamentReview(ctx, registry, outbox), s.RunRandomGroups(ctx, registry, outbox, syncChat), s.RunExpiry(ctx, registry, outbox))
	})
}

func (s EventScheduler) RunTournamentReview(ctx context.Context, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox) error {
	return runEventJob(ctx, registry, outbox, eventJob{key: "event-tournament-review", started: "Scheduled tournament review started.", completed: "Reviewed scheduled tournament stages and synchronized advancing members.", failed: "Scheduled tournament review failed.", unit: "admin.jobs.table.affected", execute: func(box jobs.Outbox, run *jobs.JobRun) (int, error) {
		scope, err := eventWorkspaceCriteria(ctx, box.DB, run.Group, box.Routing)
		if err != nil {
			return 0, err
		}
		reviewed, err := ReviewTournamentStages(ctx, box.DB, scope, run.Started)
		if err != nil {
			return 0, err
		}
		synced, err := s.syncAdvancing(ctx, box, scope)
		return reviewed + synced, err
	}})
}

func (s EventScheduler) RunRandomGroups(ctx context.Context, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox, syncChat RoomChatSync) error {
	return runEventJob(ctx, registry, outbox, eventJob{key: RandomRule, started: "admin.jobs.run.detail.scheduled.random.started", completed: "admin.jobs.run.detail.generated.scheduled", failed: "admin.jobs.run.detail.matched.failed", unit: "admin.jobs.table.users", execute: func(box jobs.Outbox, run *jobs.JobRun) (int, error) {
		_, affected, err := s.AssignRandomGroups(ctx, box, run, syncChat)
		return affected, err
	}})
}

func (s EventScheduler) AssignRandomGroups(ctx context.Context, box jobs.Outbox, run *jobs.JobRun, syncChat RoomChatSync) (int, int, error) {
	scope, err := eventWorkspaceCriteria(ctx, box.DB, run.Group, box.Routing)
	if err != nil {
		return 0, 0, err
	}
	filter := bson.M{"workspaceGroupId": scope}
	var sources []string
	for _, p := range run.Config.Parameters {
		if strings.TrimSpace(p.Key) == "jobs.process.randomGroups.sourceEventIds" {
			sources = append(sources, strings.FieldsFunc(p.TextValue, func(r rune) bool { return r == ',' || r == ';' || unicode.IsSpace(r) })...)
		}
	}
	if ids := util.DistinctIDs(sources); len(ids) > 0 {
		filter["sourceId"] = bson.M{"$in": ids}
	}
	totals := groupTotals{users: map[string]bool{}}
	notices, code := s.generateRandomPlans(ctx, box, nil, filter, false, syncChat, &totals)
	if code != 200 {
		return 0, 0, fmt.Errorf("random grouping failed (%d)", code)
	}
	for _, n := range notices {
		if _, err := box.Enqueue(ctx, n); err != nil {
			return 0, 0, err
		}
	}
	return totals.plans, len(totals.users), nil
}

func (s EventScheduler) RunInvitations(ctx context.Context, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox) error {
	return runEventJob(ctx, registry, outbox, eventJob{key: inviteRule, started: "Scheduled event auto-inviter started.", completed: "Processed scheduled wait-list and automatic invitations.", failed: "Unable to process scheduled wait-list and automatic invitations.", unit: "admin.jobs.table.affected", execute: func(box jobs.Outbox, run *jobs.JobRun) (int, error) {
		return s.runInvitationGroup(ctx, box, registry.Redis, run.Group)
	}})
}

func runEventJob(ctx context.Context, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox, task eventJob) error {
	rules, err := registry.ConfiguredGroups(ctx, task.key)
	if err != nil {
		return err
	}
	var failure error
	for _, job := range rules {
		run, err := job.Begin(ctx, jobs.ScheduledJob, task.started, cmp.Or(task.actor, "scheduler"), time.Now())
		if err != nil {
			failure = errors.Join(failure, err)
			continue
		}
		if run == nil {
			continue
		}
		outbox.Group = ""
		if job.Group != nil {
			outbox.Group = *job.Group
		}
		var count int
		if _, err = run.ClaimPending(ctx); err == nil {
			count, err = task.execute(outbox, run)
		}
		if err != nil {
			restoreErr := run.RestorePending(ctx, task.unit)
			_, finishErr := run.Finish(ctx, 0, "failed", task.failed)
			failure = errors.Join(failure, err, restoreErr, finishErr)
		} else {
			detail := task.completed
			if task.detail != nil {
				detail = task.detail()
			}
			if _, err = run.Finish(ctx, count, "completed", detail); err == nil {
				continue
			}
			failure = errors.Join(failure, err)
		}
	}
	return failure
}

func (s EventScheduler) runInvitationGroup(ctx context.Context, outbox jobs.Outbox, client redis.Client, group *string) (int, error) {
	db := outbox.DB
	scope, err := eventWorkspaceCriteria(ctx, db, group, outbox.Routing)
	if err != nil {
		return 0, err
	}
	pipeline := bson.A{
		bson.M{"$match": bson.M{"ownerType": "event", "status": "pending", "requestKind": bson.M{"$in": bson.A{"waitlist", "waitlist-invite"}}}},
		bson.M{"$group": bson.M{"_id": "$ownerId"}},
	}
	pipeline = append(pipeline, eventOwnerFilter("_id", scope)...)
	cursor, err := db.Collection("activityMembers").Aggregate(ctx, pipeline)
	if err != nil {
		return 0, err
	}
	defer cursor.Close(ctx)
	total := 0
	for cursor.Next(ctx) {
		var row bson.M
		if err = cursor.Decode(&row); err != nil {
			return 0, err
		}
		id := memberText(row, "_id")
		event, err := JoinEventRecord(ctx, db, id, false)
		if err != nil {
			return 0, err
		}
		if event == nil || memberText(event, "cancelledAtIso") != "" {
			continue
		}
		n, err := s.sweepWaitlist(ctx, outbox, event, db)
		if err != nil {
			return 0, err
		}
		total += n
	}
	if err = cursor.Err(); err != nil {
		return 0, err
	}
	count, code := s.GeneratePriorityPlans(ctx, outbox, client, bson.M{"autoInviter": true, "workspaceGroupId": scope})
	if code != 200 {
		return 0, fmt.Errorf("priority invitation failed (%d)", code)
	}
	return total + count, nil
}

func runScheduledGroups(ctx context.Context, registry *jobs.NotificationRuleRegistry, outbox jobs.Outbox, rule, failed string, process func(*string, jobs.Outbox) error) error {
	rules, err := registry.ConfiguredGroups(ctx, rule)
	if err != nil {
		return err
	}
	var failure error
	for _, job := range rules {
		outbox.Group = ""
		if job.Group != nil {
			outbox.Group = *job.Group
		}
		err := RunScheduledGroup(ctx, job, failed, func() error { return process(job.Group, outbox) })
		if err != nil {
			failure = errors.Join(failure, err)
		}
	}
	return failure
}

func RunScheduledGroup(ctx context.Context, job jobs.JobRule, failed string, process func() error) error {
	run, err := job.Begin(ctx, jobs.ScheduledJob, "Scheduled processing started.", job.Key, time.Now())
	if err != nil || run == nil {
		return err
	}
	if err := process(); err != nil {
		_, finishErr := run.Finish(ctx, 0, "failed", failed)
		return errors.Join(err, finishErr)
	}
	_, err = run.Finish(ctx, 0, "completed", "Scheduled processing completed.")
	return err
}
