package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm/gen"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"strconv"
	"strings"
	"time"
)

const mingleSessions = "activityMingleSessions"
const mingleRounds = "activityMingleRounds"

type MingleError struct {
	Status     int            `json:"-"`
	Code       string         `json:"code"`
	Parameters map[string]int `json:"parameters"`
}

func mingleFailure(status int, code string) *MingleError {
	return &MingleError{status, code, map[string]int{}}
}
func mingleStorage() *MingleError { return mingleFailure(503, "MINGLE_ACTION_FAILED") }

func mingleEvent(ctx context.Context, db *mongo.Database, id string) (bson.M, error) {
	if id == "" {
		return nil, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": id, "generated": bson.M{"$ne": true}, "mode": "Mingle"})
	if err != nil {
		return nil, err
	}
	rank := func(row bson.M) int {
		n := 0
		if memberText(row, "ownerUserId") == memberText(row, "creatorUserId") {
			n = 2
		}
		if StoredStatus(row) == "A" {
			n++
		}
		return n
	}
	var best bson.M
	for _, row := range rows {
		if best == nil || rank(row) > rank(best) || rank(row) == rank(best) && memberText(row, "updatedDate") > memberText(best, "updatedDate") {
			best = row
		}
	}
	return best, nil
}

func mingleSub(round int) string {
	if round < 1 {
		return ""
	}
	return "mingle-round-" + strconv.Itoa(round)
}
func mingleGroup(id string, round, table int) string {
	if id == "" || round < 1 || table < 1 {
		return ""
	}
	return id + ":" + mingleSub(round) + ":table:" + strconv.Itoa(table)
}

func storedTables(round bson.M) []gen.MingleTable {
	raw, _ := round["tables"].(bson.A)
	tables := make([]gen.MingleTable, 0, len(raw))
	for _, v := range raw {
		if t, ok := v.(bson.M); ok {
			tables = append(tables, gen.MingleTable{Number: accounts.Count(t["tableNumber"]), Members: accounts.ProfileStrings(t["memberUserIds"])})
		}
	}
	return tables
}

// Completed rounds retain their final membership even if a later round moves a participant.
func effectiveTables(ctx context.Context, db *mongo.Database, round bson.M) ([]gen.MingleTable, error) {
	tables := storedTables(round)
	if len(tables) == 0 || round["status"] == "COMPLETED" {
		return tables, nil
	}
	ids := make([]string, len(tables))
	for i, t := range tables {
		ids[i] = mingleGroup(memberText(round, "eventId"), accounts.Count(round["roundNumber"]), t.Number)
	}
	rosters, err := loadOwnerRosters(ctx, db, "group", ids)
	if err != nil {
		return nil, err
	}
	for i, id := range ids {
		tables[i].Members, _ = orderedMemberIDs(rosters[id], nil, nil)
	}
	return tables, nil
}

func mingleSeconds(session bson.M, now time.Time) int64 {
	if session["status"] == "PAUSED" {
		return int64(accounts.Count(session["pausedRemainingSeconds"]))
	}
	if end := util.ParseInstant(memberText(session, "phaseEndsAtIso")); end != nil {
		return max(0, int64(end.Sub(now)/time.Second))
	}
	return 0
}

func mingleState(ctx context.Context, db *mongo.Database, user, event, session bson.M, requested int) (*dto.MingleState, *MingleError) {
	id, actor := memberText(session, "eventId"), memberText(user, "userId")
	manager, err := access.CanManageEvent(ctx, db, id, user)
	if err != nil {
		return nil, mingleStorage()
	}
	snapshot, err := JoinSnapshot(ctx, db, id)
	if err != nil {
		return nil, mingleStorage()
	}
	accepted := joinHas(snapshot, "acceptedMemberUserIds", actor)
	if !manager && !accepted {
		return nil, nil
	}
	config := normalizeMingle(resourceMap(event, "mingleConfiguration"))
	if config == nil {
		return nil, mingleFailure(409, "MINGLE_CONFIGURATION_REQUIRED")
	}
	number := accounts.Count(session["currentRoundNumber"])
	if requested <= 0 {
		requested = number
	}
	prev, err := store.One[bson.M](db.Collection(mingleRounds).FindOne(ctx, bson.M{"eventId": id, "roundNumber": requested}))
	if err != nil {
		return nil, mingleStorage()
	}
	var round bson.M
	if prev != nil {
		round = *prev
		number = accounts.Count(round["roundNumber"])
	}
	tables, err := effectiveTables(ctx, db, round)
	if err != nil {
		return nil, mingleStorage()
	}
	stamp := func(key string) *string {
		s, ok := session[key].(string)
		if !ok {
			return nil
		}
		return &s
	}
	state := &dto.MingleState{EventID: id, EventTitle: memberText(event, "title"), Status: memberText(session, "status"), RoundNumber: number, PlannedRounds: accounts.Count(config["plannedRounds"]),
		PhaseStartedAtISO: stamp("phaseStartedAtIso"), PhaseEndsAtISO: stamp("phaseEndsAtIso"), RemainingSeconds: mingleSeconds(session, time.Now()), Tables: []dto.MingleTable{}, CanManage: manager, Revision: accounts.Count(session["revision"])}
	var ids []string
	var visible []gen.MingleTable
	for _, t := range tables {
		own := slices.Contains(t.Members, actor)
		if own && state.TableNumber == nil {
			state.TableNumber = &t.Number
		} else if !manager {
			continue
		}
		visible = append(visible, t)
		ids = append(ids, t.Members...)
	}
	state.WaitingForTable = state.TableNumber == nil && accepted
	profiles, err := memberProfiles(ctx, db, ids, bson.M{"name": 1, "initials": 1, "images": 1})
	if err != nil {
		return nil, mingleStorage()
	}
	for _, t := range visible {
		table := dto.MingleTable{TableNumber: t.Number, SubEventID: mingleSub(number), MemberOwnerID: mingleGroup(id, number, t.Number), Participants: []dto.MingleParticipant{}}
		for _, uid := range t.Members {
			u := profiles[uid]
			name := cmp.Or(memberText(u, "name"), uid)
			p := dto.MingleParticipant{UserID: uid, Name: name, Initials: cmp.Or(memberText(u, "initials"), eventInitials(name, "?"))}
			if images := accounts.ProfileStrings(u["images"]); len(images) > 0 {
				p.AvatarURL = &images[0]
			}
			table.Participants = append(table.Participants, p)
		}
		state.Tables = append(state.Tables, table)
	}
	return state, nil
}

func QueryMingle(ctx context.Context, db *mongo.Database, user bson.M, id string, round int) (*dto.MingleState, *MingleError) {
	filter := bson.M{"eventId": id}
	opts := options.Find()
	if id == "" {
		filter = bson.M{"status": bson.M{"$in": bson.A{"ROUND", "BREAK", "PAUSED"}}}
		opts.SetSort(bson.D{{Key: "updatedAtIso", Value: -1}})
		round = 0
	}
	sessions, err := db.Collection(mingleSessions).Find(ctx, filter, opts)
	if err != nil {
		return nil, mingleStorage()
	}
	defer sessions.Close(ctx)
	for sessions.Next(ctx) {
		var session bson.M
		if sessions.Decode(&session) != nil {
			return nil, mingleStorage()
		}
		event, err := mingleEvent(ctx, db, memberText(session, "eventId"))
		if err != nil {
			return nil, mingleStorage()
		}
		if event == nil || memberText(event, "workspaceGroupId") != memberText(user, "workspaceGroupId") {
			continue
		}
		state, failure := mingleState(ctx, db, user, event, session, round)
		if state != nil || failure != nil {
			return state, failure
		}
	}
	if sessions.Err() != nil {
		return nil, mingleStorage()
	}
	return nil, nil
}

func EnsureMingleIndexes(ctx context.Context, db *mongo.Database) error {
	index := func(name string, unique bool, keys ...string) mongo.IndexModel {
		fields := bson.D{}
		for _, key := range keys {
			fields = append(fields, bson.E{Key: key, Value: 1})
		}
		opts := options.Index().SetName(name)
		if unique {
			opts.SetUnique(true)
		}
		return mongo.IndexModel{Keys: fields, Options: opts}
	}
	if _, err := db.Collection(mingleSessions).Indexes().CreateMany(ctx, []mongo.IndexModel{
		index("mingle_session_event", true, "eventId"), index("mingle_session_encounters_due", false, "status", "encountersPublished", "updatedAtIso"), index("mingle_session_status_due", false, "status", "phaseEndsAtIso"),
	}); err != nil {
		return err
	}
	_, err := db.Collection(mingleRounds).Indexes().CreateMany(ctx, []mongo.IndexModel{
		index("mingle_round_meetings_due", false, "status", "meetingsProjected", "completedAtIso"), index("mingle_round_event_number", true, "eventId", "roundNumber"), index("mingle_round_event_status", false, "eventId", "status"),
	})
	return err
}

type mingleAssignment struct {
	Members []string
	Tables  []gen.MingleTable
}

func (s EventScheduler) planMingle(ctx context.Context, db *mongo.Database, event, config bson.M, n int) (mingleAssignment, *MingleError) {
	var plan mingleAssignment
	id := memberText(event, "sourceId")
	snapshot, err := JoinSnapshot(ctx, db, id)
	if err != nil {
		return plan, mingleStorage()
	}
	plan.Members, _ = snapshot["acceptedMemberUserIds"].([]string)
	if len(plan.Members) < 2 {
		return plan, &MingleError{409, "MINGLE_MEMBERS_INSUFFICIENT", map[string]int{"accepted": len(plan.Members), "required": 2}}
	}
	priority, err := priorityEnabled(ctx, db, memberText(event, "workspaceGroupId"))
	if err != nil {
		return plan, mingleStorage()
	}
	request := gen.MingleRequest{Members: plan.Members, GroupSize: accounts.Count(config["groupSize"]), Round: n, Genders: map[string]string{}, Balance: config["requireGenderBalance"] == true, Random: !priority}
	if priority {
		graph, err := s.Graph(ctx, db, plan.Members)
		if err != nil {
			return plan, mingleStorage()
		}
		request.Graph = algorithm.NewPlanner(graph)
	}
	if request.Balance {
		profiles, err := memberProfiles(ctx, db, plan.Members, bson.M{"gender": 1})
		if err != nil {
			return plan, mingleStorage()
		}
		for uid, u := range profiles {
			request.Genders[uid] = memberText(u, "gender")
		}
	}
	history, err := store.Find[bson.M](ctx, db.Collection(mingleRounds), bson.M{"eventId": id, "status": "COMPLETED"}, options.Find().SetProjection(bson.M{"tables": 1}))
	if err != nil {
		return plan, mingleStorage()
	}
	for _, r := range history {
		for _, table := range storedTables(r) {
			request.Previous = append(request.Previous, table.Members)
		}
	}
	plan.Tables = request.Generate()
	if len(plan.Tables) == 0 {
		code := "MINGLE_TABLE_ASSIGNMENT_UNAVAILABLE"
		if request.Balance {
			code += "_GENDER_BALANCE"
		}
		return plan, &MingleError{409, code, map[string]int{"accepted": len(plan.Members), "groupSize": request.GroupSize}}
	}
	return plan, nil
}

func mingleWriteError(err error) *MingleError {
	if mongo.IsDuplicateKeyError(err) {
		return mingleFailure(409, "MINGLE_STATE_CHANGED")
	}
	if err != nil {
		return mingleStorage()
	}
	return nil
}

func (p mingleAssignment) start(ctx context.Context, db *mongo.Database, id, actor, stamp string, n int) *MingleError {
	_, err := db.Collection(mingleRounds).InsertOne(ctx, bson.M{"eventId": id, "roundNumber": n, "status": "ACTIVE", "tables": p.Tables, "assignmentCreatedAtIso": stamp, "startedAtIso": stamp, "createdByUserId": actor})
	if err != nil {
		return mingleWriteError(err)
	}
	keys := make([]string, len(p.Tables))
	for i, t := range p.Tables {
		keys[i] = mingleGroup(id, n, t.Number)
	}
	current, err := ownerRosterFields(ctx, db, "group", keys, bson.M{"ownerId": 1, "userId": 1, "status": 1, "role": 1, "syncKey": 1, "updatedDate": 1})
	if err != nil {
		return mingleStorage()
	}
	for i, t := range p.Tables {
		if status := syncAcceptedOwnerMembers(ctx, db, "group", keys[i], actor, t.Members, current[keys[i]], stamp); status != 200 {
			return mingleFailure(status, "MINGLE_ACTION_FAILED")
		}
	}
	return nil
}

func finishMingleRound(ctx context.Context, db *mongo.Database, id string, n int, stamp string) *MingleError {
	coll := db.Collection(mingleRounds)
	filter := bson.M{"eventId": id, "roundNumber": n, "status": bson.M{"$ne": "COMPLETED"}}
	round, err := store.One[bson.M](coll.FindOne(ctx, filter))
	if err != nil || round == nil {
		return mingleWriteError(err)
	}
	tables, err := effectiveTables(ctx, db, *round)
	if err != nil {
		return mingleStorage()
	}
	_, err = coll.UpdateOne(ctx, filter, bson.M{"$set": bson.M{"status": "COMPLETED", "completedAtIso": stamp, "tables": tables}})
	return mingleWriteError(err)
}

func (p mingleAssignment) notify(ctx context.Context, outbox notify.NotificationDelivery, event bson.M, actor string, n int) *MingleError {
	id, number := memberText(event, "sourceId"), strconv.Itoa(n)
	const logo = "/assets/logo/heart.webp"
	send := func(recipients []string, table int) error {
		if len(recipients) == 0 {
			return nil
		}
		intent := notify.NotificationIntent{EntityType: "event", EntityID: id, RecipientScope: "mingle-table", RecipientUserIDs: recipients, CreatedUser: actor, ClickURL: "/game?mingleEventId=" + id, IconURL: cmp.Or(memberText(event, "imageUrl"), logo), BadgeURL: logo, Payload: map[string]string{"eventId": id, "roundNumber": number, "mingle": "true"}}
		if table > 0 {
			t := strconv.Itoa(table)
			intent.Type, intent.Tag = "mingle-table-assignment", "mingle-table-"+id+"-"+number
			intent.Title, intent.Body = "Your Speed meeting table is ready", "Go to Table "+t+" for round "+number+"."
			intent.Payload["tableNumber"] = t
		} else {
			intent.Type, intent.Tag = "mingle-table-waiting", "mingle-waiting-"+id+"-"+number
			intent.Title, intent.Body = "Speed meeting round started", "Waiting for a table assignment."
		}
		_, err := outbox.Enqueue(ctx, intent)
		return err
	}
	seated := map[string]bool{actor: true}
	for _, t := range p.Tables {
		var recipients []string
		for _, uid := range t.Members {
			seated[uid] = true
			if uid != actor {
				recipients = append(recipients, uid)
			}
		}
		if send(recipients, t.Number) != nil {
			return mingleStorage()
		}
	}
	var waiting []string
	for _, uid := range p.Members {
		if !seated[uid] {
			waiting = append(waiting, uid)
		}
	}
	if send(waiting, 0) != nil {
		return mingleStorage()
	}
	return nil
}

func (s EventScheduler) ApplyMingle(ctx context.Context, db *mongo.Database, user bson.M, outbox notify.NotificationDelivery, q dto.MingleActionRequest) (*dto.MingleState, *MingleError) {
	id := listParam(q.EventID)
	event, err := mingleEvent(ctx, db, id)
	if err != nil {
		return nil, mingleStorage()
	}
	if event == nil || memberText(event, "workspaceGroupId") != memberText(user, "workspaceGroupId") {
		return nil, mingleFailure(404, "MINGLE_EVENT_NOT_FOUND")
	}
	manager, err := access.CanManageEvent(ctx, db, id, user)
	if err != nil {
		return nil, mingleStorage()
	}
	if !manager {
		return nil, mingleFailure(403, "MINGLE_MANAGE_FORBIDDEN")
	}
	lock := eventJoinLock(id)
	lock.Lock()
	defer lock.Unlock()
	session, failure := s.changeMingle(ctx, db, outbox, event, id, memberText(user, "userId"), strings.ToLower(listParam(q.Action)), q.ExpectedRevision, time.Now(), false)
	if failure != nil {
		return nil, failure
	}
	return mingleState(ctx, db, user, event, session, 0)
}

func (s EventScheduler) changeMingle(ctx context.Context, db *mongo.Database, outbox notify.NotificationDelivery, event bson.M, id, actor, action string, expected *int32, now time.Time, automatic bool) (bson.M, *MingleError) {
	coll := db.Collection(mingleSessions)
	stored, err := store.One[bson.M](coll.FindOne(ctx, bson.M{"eventId": id}))
	if err != nil {
		return nil, mingleStorage()
	}
	session := bson.M{}
	if stored != nil {
		session = *stored
	}
	revision := accounts.Count(session["revision"])
	if expected != nil && int(*expected) != revision {
		return nil, mingleFailure(409, "MINGLE_STATE_CHANGED")
	}
	status := memberText(session, "status")
	timed := status == "ROUND" || status == "BREAK"
	if automatic {
		end := util.ParseInstant(memberText(session, "phaseEndsAtIso"))
		if !timed || end == nil || end.After(now) {
			return session, nil
		}
		if event == nil {
			action = "complete"
		}
	}
	switch action {
	case "start":
		if timed || status == "PAUSED" {
			return session, nil
		}
	case "next", "advance", "pause", "resume", "complete", "stop":
		if stored == nil {
			return nil, mingleFailure(409, "MINGLE_SESSION_NOT_STARTED")
		}
	default:
		return nil, mingleFailure(400, "MINGLE_ACTION_UNSUPPORTED")
	}
	n := accounts.Count(session["currentRoundNumber"])
	stamp := util.ISO(now)
	phase := func(next string, duration time.Duration) {
		session["status"], session["phaseStartedAtIso"], session["phaseEndsAtIso"] = next, stamp, util.ISO(now.Add(duration))
		session["pausedFromStatus"], session["pausedRemainingSeconds"] = nil, nil
	}
	var assignment mingleAssignment
	complete := action == "complete" || action == "stop"
	switch action {
	case "pause":
		if !timed {
			return session, nil
		}
		remaining := mingleSeconds(session, now)
		session["pausedFromStatus"], session["pausedRemainingSeconds"] = status, remaining
		session["status"], session["phaseEndsAtIso"] = "PAUSED", nil
	case "resume":
		if status != "PAUSED" {
			return session, nil
		}
		next := "ROUND"
		if session["pausedFromStatus"] == "BREAK" {
			next = "BREAK"
		}
		phase(next, time.Duration(mingleSeconds(session, now))*time.Second)
	case "start", "next", "advance":
		config := normalizeMingle(resourceMap(event, "mingleConfiguration"))
		if config == nil {
			return nil, mingleFailure(409, "MINGLE_CONFIGURATION_REQUIRED")
		}
		start := action == "start" || status == "COMPLETED" && !automatic
		if !start && !timed {
			return nil, mingleFailure(409, "MINGLE_STATE_CANNOT_ADVANCE")
		}
		if n+1 > accounts.Count(config["plannedRounds"]) {
			if start {
				return nil, mingleFailure(409, "MINGLE_ROUND_LIMIT_REACHED")
			}
			complete = true
		} else if status == "ROUND" {
			if failure := finishMingleRound(ctx, db, id, n, stamp); failure != nil {
				return nil, failure
			}
			phase("BREAK", time.Duration(accounts.Count(config["breakDurationMinutes"]))*time.Minute)
		} else {
			n++
			var failure *MingleError
			assignment, failure = s.planMingle(ctx, db, event, config, n)
			if failure != nil {
				return nil, failure
			}
			if failure = assignment.start(ctx, db, id, actor, stamp, n); failure != nil {
				return nil, failure
			}
			session["currentRoundNumber"] = n
			phase("ROUND", time.Duration(accounts.Count(config["roundDurationMinutes"]))*time.Minute)
		}
	}
	if complete {
		if status == "COMPLETED" {
			return session, nil
		}
		if status == "ROUND" || status == "PAUSED" && session["pausedFromStatus"] == "ROUND" {
			if failure := finishMingleRound(ctx, db, id, n, stamp); failure != nil {
				return nil, failure
			}
		}
		phase("COMPLETED", 0)
		session["phaseEndsAtIso"], session["encountersPublished"] = nil, false
	}
	session["revision"], session["updatedAtIso"], session["updatedByUserId"] = revision+1, stamp, actor
	if stored == nil {
		session["_id"], session["eventId"], session["documentVersion"] = bson.NewObjectID(), id, int64(0)
		session["createdAtIso"], session["createdByUserId"] = stamp, actor
		_, err = coll.InsertOne(ctx, session)
	} else {
		filter := bson.M{"_id": session["_id"], "documentVersion": session["documentVersion"]}
		session["documentVersion"] = eventRevision(session["documentVersion"]) + 1
		var result *mongo.UpdateResult
		result, err = coll.ReplaceOne(ctx, filter, session)
		if err == nil && result.MatchedCount != 1 {
			return nil, mingleFailure(409, "MINGLE_STATE_CHANGED")
		}
	}
	if err != nil {
		return nil, mingleWriteError(err)
	}
	if len(assignment.Tables) > 0 {
		if failure := assignment.notify(ctx, outbox, event, actor, n); failure != nil {
			return nil, failure
		}
	}
	return session, nil
}
