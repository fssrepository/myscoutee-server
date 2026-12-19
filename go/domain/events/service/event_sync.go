package service

import (
	"cmp"
	"context"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/dto"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"maps"
	"reflect"
	"slices"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	policy "github.com/fssrepository/myscoutee-base/server/go/domain/access/security"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/mapper"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type EventSync struct {
	Reasons, PublicReasons, Removed, Assigned []string
	ID, Actor                                 string
	Before, Event                             bson.M
	Published, Unchanged                      bool
}

// Only fields on the editor DTO can enter the record. The roster and lifecycle fields come from storage.
func beginEventSync(ctx context.Context, db *mongo.Database, user, fields bson.M) (*EventSync, int) {
	id, actor := memberText(fields, "id"), memberText(user, "userId")
	if id == "" || actor == "" {
		return nil, 200
	}
	owner := cmp.Or(memberText(fields, "creatorUserId"), actor)
	collection := db.Collection("events")
	existing, err := store.One[bson.M](collection.FindOne(ctx, bson.M{"ownerUserId": owner, "sourceId": id}))
	if err != nil {
		return nil, 503
	}
	var allowed bool
	var before bson.M
	if existing == nil {
		allowed, err = policy.Allows(ctx, db, "event.create", actor, owner, id, nil)
		if err == nil && allowed {
			// Membership and runtime data are addressed by sourceId across owner copies.
			other, readErr := store.One[bson.M](collection.FindOne(ctx, bson.M{"sourceId": id}, options.FindOne().SetProjection(bson.M{"_id": 1})))
			if readErr != nil {
				return nil, 503
			}
			if other != nil {
				return nil, 200
			}
		}
	} else {
		before = *existing
		if memberText(before, "workspaceGroupId") != memberText(user, "workspaceGroupId") {
			return nil, 200
		}
		allowed, err = access.EventMemberAllowed(ctx, db, "event.edit", id, user)
	}
	if err != nil {
		return nil, 503
	}
	if !allowed {
		return nil, 200
	}
	roster, err := JoinSnapshot(ctx, db, id)
	if err != nil {
		return nil, 503
	}
	row := bson.M{}
	maps.Copy(row, before)
	maps.Copy(row, roster)
	row["workspaceGroupId"] = user["workspaceGroupId"]
	row["updatedUser"], row["updatedDate"] = actor, util.ISO(time.Now())
	if before == nil || StoredStatus(before) != "A" {
		row["creatorUserId"], row["ownerUserId"], row["sourceId"] = owner, owner, id
	}
	return &EventSync{ID: id, Actor: actor, Before: before, Event: row, Published: before != nil && StoredStatus(before) == "A"}, 200
}

func normalizeMingle(input bson.M) bson.M {
	if input == nil {
		return nil
	}
	bound := func(key string, low, high, fallback int) int {
		if input[key] == nil {
			return fallback
		}
		return min(high, max(low, accounts.Count(input[key])))
	}
	return bson.M{"groupSize": bound("groupSize", 2, 20, 4), "plannedRounds": bound("plannedRounds", 1, 100, 4),
		"roundDurationMinutes": bound("roundDurationMinutes", 1, 240, 20), "breakDurationMinutes": bound("breakDurationMinutes", 0, 60, 5),
		"requireGenderBalance": input["requireGenderBalance"] != false}
}

func (s *EventSync) managePublished(ctx context.Context, db *mongo.Database, fields bson.M) error {
	old, row := s.Before, s.Event
	requested := fields["capacityMax"]
	if requested == nil {
		requested = old["capacityMax"]
	}
	total := max(accounts.Count(requested), accounts.Count(row["acceptedMembers"]))
	row["capacityMax"] = nil
	if total > 0 {
		row["capacityMax"] = total
	}
	row["capacityTotal"] = total
	row["full"] = total > 0 && accounts.Count(row["acceptedMembers"]) >= total
	row["ticketing"] = old["ticketing"] == true || fields["ticketing"] == true
	s.Unchanged = accounts.Count(old["capacityMax"]) == total && (old["ticketing"] == true) == row["ticketing"]
	if mapper.EventMode(memberText(old, "mode")) != "Mingle" {
		return nil
	}
	previous, _ := old["mingleConfiguration"].(bson.M)
	input, _ := fields["mingleConfiguration"].(bson.M)
	current, candidate := normalizeMingle(previous), normalizeMingle(input)
	if current == nil {
		current = candidate
	} else if candidate != nil {
		session, err := store.One[bson.M](db.Collection("activityMingleSessions").FindOne(ctx, bson.M{"eventId": s.ID}, options.FindOne().SetProjection(bson.M{"currentRoundNumber": 1})))
		if err != nil {
			return err
		}
		minimum := 1
		if session != nil {
			minimum = min(100, max(1, accounts.Count((*session)["currentRoundNumber"])))
		}
		current["plannedRounds"] = max(minimum, accounts.Count(candidate["plannedRounds"]))
	}
	if current != nil {
		row["mingleConfiguration"] = current
		for key, value := range current {
			if previous[key] == nil {
				s.Unchanged = false
				break
			}
			if key == "requireGenderBalance" {
				s.Unchanged = s.Unchanged && previous[key] == value
			} else {
				s.Unchanged = s.Unchanged && mapper.ListNumber(previous, key) == float64(value.(int))
			}
		}
	}
	return nil
}

func syncDate(value, fallback string) string {
	if value == "" {
		return fallback
	}
	if t := util.ParseInstant(value); t != nil {
		return util.ISO(*t)
	}
	for _, layout := range []string{"2006-01-02T15:04:05", "2006-01-02T15:04"} {
		if t, err := time.Parse(layout, value); err == nil {
			return util.ISO(t)
		}
	}
	return value
}

func eventFrequency(value string) string {
	switch strings.ToLower(value) {
	case "custom":
		return "Custom"
	case "daily":
		return "Daily"
	case "weekly":
		return "Weekly"
	case "bi-weekly", "biweekly":
		return "Bi-weekly"
	case "monthly":
		return "Monthly"
	case "yearly", "annual", "annually":
		return "Yearly"
	}
	return "One-time"
}

func (s *EventSync) setImages(q *dto.EventSyncRequest) int {
	old := s.Before
	urls := accounts.ProfileStrings(old["imageUrls"])
	if old["imageUrls"] == nil && memberText(old, "imageUrl") != "" {
		urls = []string{memberText(old, "imageUrl")}
	}
	if q.ImageURLs != nil || q.ImageURL != nil {
		if q.ImageURLs != nil {
			urls = *q.ImageURLs
		} else {
			urls = append([]string{listParam(q.ImageURL)}, urls[min(1, len(urls)):]...)
		}
		urls = util.DistinctIDs(urls)
		if len(urls) > 5 {
			return 400
		}
	}
	details := q.ImageDetails
	if details == nil && old["imageDetails"] != nil {
		raw, err := bson.Marshal(old["imageDetails"])
		if err != nil || bson.Unmarshal(raw, &details) != nil {
			return 503
		}
	}
	normalized, err := media.NormalizeImageDetails(details, urls)
	if err != nil {
		return 400
	}
	s.Event["imageUrl"] = ""
	if len(urls) > 0 {
		s.Event["imageUrl"] = urls[0]
	}
	s.Event["imageUrls"], s.Event["imageDetails"] = urls, normalized
	return 200
}

func eventInitials(name, fallback string) string {
	switch len(strings.Fields(name)) {
	case 0:
		return fallback
	case 1:
		r := []rune(name)
		return strings.ToUpper(string(r[:min(len(r), 2)]))
	default:
		return util.Initials(name)
	}
}

func (s *EventSync) setDefinition(user, fields bson.M) {
	old, row := s.Before, s.Event
	get := func(key string) string { return memberText(fields, key) }
	inherited := func(key string) string { return cmp.Or(get(key), memberText(old, key)) }
	now := memberText(row, "updatedDate")
	if old == nil {
		row["_id"], row["syncKey"] = bson.NewObjectID(), get("syncKey")
		row["createdDate"], row["createdUser"] = now, s.Actor
	}
	if memberText(row, "syncKey") == "" {
		row["syncKey"] = util.UUID()
	}
	for _, key := range []string{"title", "subtitle", "timeframe"} {
		row[key] = get(key)
	}
	row["activity"], row["unread"] = accounts.Count(fields["activity"]), accounts.Count(old["unread"])
	row["status"] = "A"
	if strings.EqualFold(get("status"), "DR") {
		row["status"] = "DR"
	}
	name := cmp.Or(get("creatorName"), memberText(user, "name"))
	initials := get("creatorInitials")
	if initials == "" {
		initials = eventInitials(name, "U")
	}
	row["avatar"], row["creatorInitials"], row["creatorName"] = initials, initials, name
	row["creatorGender"] = cmp.Or(get("creatorGender"), memberText(user, "gender"))
	row["creatorCity"] = cmp.Or(get("creatorCity"), memberText(user, "city"))
	row["visibility"], row["blindMode"] = cmp.Or(inherited("visibility"), "Public"), cmp.Or(inherited("blindMode"), "Open Event")
	start := syncDate(get("startAtIso"), cmp.Or(memberText(old, "startAtIso"), now))
	end := syncDate(get("endAtIso"), start)
	row["startAtIso"], row["endAtIso"] = start, end
	if old == nil || end != cmp.Or(memberText(old, "endAtIso"), memberText(old, "startAtIso")) {
		row["expired"] = false
	}
	delete(row, "distanceKm")
	row["sourceLink"] = get("sourceLink")
	if fields["sourceLink"] == nil {
		row["sourceLink"] = memberText(old, "sourceLink")
	}
	row["location"] = inherited("location")
	coords, _ := fields["locationCoordinates"].(bson.M)
	if coords == nil {
		coords, _ = old["locationCoordinates"].(bson.M)
	}
	if coords == nil {
		coords, _ = user["locationCoordinates"].(bson.M)
	}
	row["locationCoordinates"], row["locationGeo"] = coords, nil
	if coords["longitude"] != nil && coords["latitude"] != nil {
		row["locationGeo"] = bson.M{"type": "Point", "coordinates": bson.A{coords["longitude"], coords["latitude"]}}
	}
	for _, key := range []string{"capacityMin", "capacityMax"} {
		row[key] = nil
		if fields[key] != nil {
			row[key] = accounts.Count(fields[key])
		}
	}
	accepted := accounts.Count(row["acceptedMembers"])
	total := max(accepted, accounts.Count(row["capacityMax"]), accounts.Count(fields["capacityTotal"]))
	if total == 0 {
		total = accounts.Count(row["capacityTotal"])
		if row["capacityTotal"] == nil {
			total = accounts.Count(old["capacityTotal"])
		}
	}
	row["capacityTotal"], row["full"] = total, total > 0 && accepted >= total
	for _, key := range []string{"autoInviter", "ticketing", "approvalRequired", "generated", "paymentDeadlineEnabled"} {
		v := fields[key]
		if v == nil {
			v = old[key]
		}
		row[key] = v == true || v == nil && key == "paymentDeadlineEnabled"
	}
	if fields["pricing"] != nil {
		row["pricing"] = fields["pricing"]
	}
	row["policiesEnabled"] = fields["policiesEnabled"] == true
	for _, key := range []string{"policies", "subEventDefinitions", "topics", "slotTemplates"} {
		row[key] = bson.A{}
		if values, ok := fields[key].(bson.A); ok {
			row[key] = values
		}
	}
	topics := bson.A{}
	for _, topic := range accounts.ProfileStrings(fields["topics"]) {
		topics = append(topics, topic)
	}
	row["topics"] = topics
	parent := inherited("parentEventId")
	slot := row["generated"] == true || strings.EqualFold(inherited("eventType"), "slot") || parent != ""
	templates := row["slotTemplates"].(bson.A)
	slots := !slot && fields["slotsEnabled"] == true && len(templates) > 0
	row["frequency"], row["slotsEnabled"] = "One-time", slots
	if slots {
		row["frequency"] = eventFrequency(inherited("frequency"))
		for _, raw := range templates {
			if t, ok := raw.(bson.M); ok && t["subEventDefinitions"] == nil {
				t["subEventDefinitions"] = bson.A{}
			}
		}
	} else {
		row["slotTemplates"] = bson.A{}
	}
	row["parentEventId"], row["slotTemplateId"], row["eventType"] = nil, nil, "main"
	if slot {
		row["parentEventId"], row["slotTemplateId"], row["eventType"] = parent, inherited("slotTemplateId"), "slot"
	}
	if slot || old["upcomingSlots"] == nil {
		row["upcomingSlots"] = bson.A{}
	}
	mode := mapper.EventMode(get("mode"))
	row["mode"], row["mingleConfiguration"] = mode, nil
	if mode == "Mingle" {
		if config, ok := fields["mingleConfiguration"].(bson.M); ok {
			row["mingleConfiguration"] = normalizeMingle(config)
		}
	}
	row["subEventsEnabled"] = fields["subEventsEnabled"] != false && (mode == "Mingle" || len(row["subEventDefinitions"].(bson.A)) > 0)
	row["subEvents"] = bson.A{}
	row["rating"] = mapper.ListNumber(old, "rating")
	row["campaignId"] = nil
	if campaign := get("campaignId"); campaign != "" {
		row["campaignId"] = campaign
	}
}

func priorityEnabled(ctx context.Context, db *mongo.Database, group string) (bool, error) {
	if group == "" || group == groups.BaseID("community") {
		return true, nil
	}
	community, err := store.One[bson.M](db.Collection("communityGroups").FindOne(ctx, bson.M{"_id": store.MongoID(group), "groupType": "community"}, options.FindOne().SetProjection(bson.M{"_id": 1})))
	return community == nil, err
}

type EventSyncReads struct {
	Scores           func(context.Context, *mongo.Database, bson.M, []string) (float64, float64, error)
	ValidateCampaign func(context.Context, *mongo.Database, bson.M, string) int
}

func (reads EventSyncReads) Prepare(ctx context.Context, db *mongo.Database, user bson.M, q *dto.EventSyncRequest) (*EventSync, int) {
	fields, err := shared.Document(q)
	if err != nil {
		return nil, 400
	}
	s, code := beginEventSync(ctx, db, user, fields)
	if code != 200 || s == nil {
		return nil, code
	}
	if s.Published {
		if err = s.managePublished(ctx, db, fields); err != nil {
			return nil, 503
		}
		if s.Unchanged {
			s.Event = s.Before
		}
		return s, 200
	}
	if code = s.setImages(q); code != 200 {
		return nil, code
	}
	s.setDefinition(user, fields)
	row := s.Event
	if row["autoInviter"] == true {
		enabled, err := priorityEnabled(ctx, db, memberText(user, "workspaceGroupId"))
		if err != nil {
			return nil, 503
		}
		row["autoInviter"] = enabled
	}
	hours := 4
	if q.PaymentDeadlineHours != nil {
		hours = int(*q.PaymentDeadlineHours)
	} else if s.Before["paymentDeadlineHours"] != nil {
		hours = int(mapper.ListNumber(s.Before, "paymentDeadlineHours"))
	}
	if hours < 0 {
		return nil, 400
	}
	row["paymentDeadlineHours"] = hours
	if id := memberText(row, "campaignId"); id != "" && id != memberText(s.Before, "campaignId") {
		if code = reads.ValidateCampaign(ctx, db, user, id); code != 200 {
			return nil, code
		}
	}
	accepted, _ := row["acceptedMemberUserIds"].([]string)
	ids := util.DistinctIDs(append([]string{s.Actor}, accepted...))
	row["affinity"], row["boost"], err = reads.Scores(ctx, db, row, ids)
	if err != nil {
		return nil, 503
	}
	return s, 200
}

// Normalize Mongo types and absent DTO properties before comparing the paid terms.
func eventTerms(row bson.M) (*dto.EventSyncRequest, error) {
	fields := bson.M{}
	for _, key := range strings.Fields("title subtitle timeframe startAtIso endAtIso location locationCoordinates imageUrl imageUrls sourceLink capacityMin capacityMax frequency pricing policiesEnabled policies slotsEnabled slotTemplates subEventsEnabled subEventDefinitions mode mingleConfiguration visibility blindMode topics approvalRequired paymentDeadlineHours paymentDeadlineEnabled") {
		fields[key] = row[key]
	}
	encoded, err := bson.Marshal(fields)
	if err != nil {
		return nil, err
	}
	var terms dto.EventSyncRequest
	if err = bson.Unmarshal(encoded, &terms); err != nil {
		return nil, err
	}
	return &terms, nil
}

func definitionIDs(row bson.M) []string {
	var ids []string
	collect := func(d bson.M) {
		items, _ := d["subEventDefinitions"].(bson.A)
		for i, v := range items {
			item, _ := v.(bson.M)
			ids = append(ids, cmp.Or(memberText(item, "id"), "subevent-"+strconv.Itoa(i+1)))
		}
	}
	collect(row)
	templates, _ := row["slotTemplates"].(bson.A)
	for _, raw := range templates {
		t, _ := raw.(bson.M)
		collect(t)
	}
	return util.DistinctIDs(ids)
}

func definitionFields(row bson.M, t *dto.EventSyncRequest) bson.M {
	mode := mapper.EventMode(memberText(row, "mode"))
	sig := bson.M{"subEventsEnabled": row["subEventsEnabled"] != false, "slotsEnabled": row["slotsEnabled"] == true, "mode": mode}
	if t.SubEventDefinitions != nil && len(*t.SubEventDefinitions) > 0 {
		sig["subEventDefinitions"] = *t.SubEventDefinitions
	}
	if t.SlotTemplates != nil && len(*t.SlotTemplates) > 0 {
		sig["slotTemplates"] = *t.SlotTemplates
	}
	if mode == "Mingle" {
		sig["mingleConfiguration"] = normalizeMingle(resourceMap(row, "mingleConfiguration"))
	}
	return sig
}

func (s *EventSync) compareDefinition() error {
	old, row := s.Before, s.Event
	if old == nil || s.Unchanged {
		return nil
	}
	before, err := eventTerms(old)
	if err != nil {
		return err
	}
	after, err := eventTerms(row)
	if err != nil {
		return err
	}
	if !s.Published && !reflect.DeepEqual(before, after) {
		row["paidTermsChangedAtIso"], row["paidTermsRefundsPending"], row["paidTermsChangedBy"] = row["updatedDate"], true, s.Actor
	}
	changed := func(k string) bool { return memberText(old, k) != memberText(row, k) }
	public := changed("title") || changed("location")
	if public || accounts.Count(old["capacityMin"]) != accounts.Count(row["capacityMin"]) || accounts.Count(old["capacityMax"]) != accounts.Count(row["capacityMax"]) {
		s.Reasons = append(s.Reasons, "details")
	}
	if changed("startAtIso") || changed("endAtIso") || changed("timeframe") || eventFrequency(memberText(old, "frequency")) != eventFrequency(memberText(row, "frequency")) {
		s.Reasons = append(s.Reasons, "schedule")
	}
	if !reflect.DeepEqual(definitionFields(old, before), definitionFields(row, after)) {
		s.Reasons = append(s.Reasons, "sub-events")
		keep := definitionIDs(row)
		for _, id := range definitionIDs(old) {
			if !slices.Contains(keep, id) {
				s.Removed = append(s.Removed, id)
			}
		}
	}
	for _, reason := range s.Reasons {
		if reason != "details" || public {
			s.PublicReasons = append(s.PublicReasons, reason)
		}
	}
	return nil
}

func (s *EventSync) persist(ctx context.Context, db *mongo.Database) int {
	events := db.Collection("events")
	row := s.Event
	row["version"] = eventRevision(s.Before["version"]) + 1
	var err error
	if s.Before == nil {
		_, err = events.InsertOne(ctx, row)
	} else {
		filter := bson.M{"_id": row["_id"], "version": s.Before["version"]}
		changed := bson.M{}
		for key, value := range row {
			if key != "_id" && !reflect.DeepEqual(value, s.Before[key]) {
				changed[key] = value
			}
		}
		update := bson.M{"$set": changed}
		if !s.Published && s.Before["distanceKm"] != nil {
			update["$unset"] = bson.M{"distanceKm": ""}
		}
		var result *mongo.UpdateResult
		result, err = events.UpdateOne(ctx, filter, update)
		if err == nil && result.MatchedCount != 1 {
			return 409
		}
	}
	if mongo.IsDuplicateKeyError(err) {
		return 409
	}
	if err != nil {
		return 503
	}
	return 200
}

func resourceAudience(rows []bson.M) []string {
	var ids []string
	for _, row := range rows {
		ids = append(ids, memberText(row, "assetOwnerUserId"))
		for _, v := range resourceMap(row, "assetSettingsByType") {
			settings, _ := v.(bson.M)
			for _, entry := range settings {
				d, _ := entry.(bson.M)
				ids = append(ids, memberText(d, "addedByUserId"))
			}
		}
		for _, v := range resourceMap(row, "supplyContributionEntriesByAssetId") {
			entries, _ := v.(bson.A)
			for _, entry := range entries {
				d, _ := entry.(bson.M)
				ids = append(ids, memberText(d, "userId"))
			}
		}
	}
	return util.DistinctIDs(ids)
}

func (s *EventSync) Save(ctx context.Context, db *mongo.Database) int {
	if s.Unchanged {
		return 200
	}
	if err := s.compareDefinition(); err != nil {
		return 503
	}
	if len(s.Reasons) > 0 {
		resources, err := EventResourceRecords(ctx, db, s.ID)
		if err != nil {
			return 503
		}
		s.Assigned = resourceAudience(resources)
	}
	return s.persist(ctx, db)
}

func (s *EventSync) SyncMainRuntime(ctx context.Context, db *mongo.Database) error {
	return syncMainRuntime(ctx, db, s.Event, util.ISO(time.Now()), s.Actor, false)
}

func (s *EventSync) RetireDefinitions(ctx context.Context, db *mongo.Database) error {
	if len(s.Removed) == 0 {
		return nil
	}
	filter := runtimeOwnerQuery(s.ID)
	filter["subEventId"] = bson.M{"$in": s.Removed}
	patch := bson.M{"$set": bson.M{"status": "D", "updatedUser": s.Actor, "updatedDate": util.ISO(time.Now())}}
	resources := db.Collection("activityResources")
	rows, err := store.Find[bson.M](ctx, resources, filter)
	if err != nil {
		return err
	}
	s.Assigned = util.DistinctIDs(append(s.Assigned, resourceAudience(rows)...))
	if _, err = resources.UpdateMany(ctx, filter, patch); err != nil {
		return err
	}
	stages := db.Collection("activitySubEventStageRuntime")
	runtimes, err := store.Find[bson.M](ctx, stages, filter, options.Find().SetProjection(bson.M{"_id": 1}))
	if err != nil || len(runtimes) == 0 {
		return err
	}
	var ids []string
	for _, r := range runtimes {
		ids = append(ids, memberID(r))
	}
	if _, err = stages.UpdateMany(ctx, filter, patch); err != nil {
		return err
	}
	_, err = db.Collection("activitySubEventGroups").UpdateMany(ctx, bson.M{"ownerId": bson.M{"$in": ids}, "status": bson.M{"$ne": "D"}}, patch)
	return err
}

func (s *EventSync) RefreshGroupCounts(ctx context.Context, db *mongo.Database) error {
	if len(s.Reasons) == 0 {
		return nil
	}
	coll := db.Collection("activitySubEventStageRuntime")
	records, err := store.Find[bson.M](ctx, coll, runtimeOwnerQuery(s.ID), options.Find().SetProjection(bson.M{"ownerId": 1, "subEventId": 1, "groupsCount": 1, "status": 1, "updatedDate": 1}))
	if err != nil || len(records) == 0 {
		return err
	}
	owners, runtimes := []string{s.ID}, []string{}
	for _, r := range records {
		owners = append(owners, memberText(r, "ownerId"))
		runtimes = append(runtimes, memberID(r))
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": bson.M{"$in": util.DistinctIDs(owners)}}, options.Find().SetProjection(bson.M{"sourceId": 1, "status": 1, "acceptedMembers": 1, "capacityMax": 1, "subEventDefinitions": 1, "subEvents": 1, "subEventsEnabled": 1, "startAtIso": 1}))
	if err != nil {
		return err
	}
	events := map[string]bson.M{}
	for _, row := range preferredListRows(rows) {
		stages, err := mapper.RuntimeStages(row)
		if err != nil {
			return err
		}
		row["subEvents"] = stages
		events[memberText(row, "sourceId")] = row
	}
	groups, err := store.Find[bson.M](ctx, db.Collection("activitySubEventGroups"), bson.M{"ownerId": bson.M{"$in": runtimes}, "status": bson.M{"$ne": "D"}}, options.Find().SetProjection(bson.M{"ownerId": 1, "groupId": 1}))
	if err != nil {
		return err
	}
	manual := map[string][]string{}
	for _, group := range groups {
		owner := memberText(group, "ownerId")
		manual[owner] = append(manual[owner], memberText(group, "groupId"))
	}
	writes := []mongo.WriteModel{}
	now := util.ISO(time.Now())
	for _, r := range records {
		owner, sub := memberText(r, "ownerId"), memberText(r, "subEventId")
		if owner == "" || sub == "" {
			continue
		}
		event := events[owner]
		if event == nil {
			event = events[s.ID]
		}
		stages, _ := event["subEvents"].(bson.A)
		for _, v := range stages {
			stage, _ := v.(bson.M)
			if memberText(stage, "id") != sub {
				continue
			}
			automatic, err := stageGroupCount(event, stage)
			if err != nil {
				return err
			}
			total := totalGroupCount(sub, automatic, manual[memberID(r)])
			if r["groupsCount"] == nil || mapper.ListNumber(r, "groupsCount") != float64(total) {
				patch := bson.M{"groupsCount": total, "updatedUser": s.Actor, "updatedDate": now}
				if memberText(r, "status") == "" {
					patch["status"] = "A"
				}
				filter := bson.M{"_id": r["_id"], "updatedDate": r["updatedDate"], "status": bson.M{"$ne": "D"}}
				writes = append(writes, mongo.NewUpdateOneModel().SetFilter(filter).SetUpdate(bson.M{"$set": patch}))
			}
			break
		}
	}
	if len(writes) > 0 {
		_, err = coll.BulkWrite(ctx, writes)
	}
	return err
}

func (s *EventSync) TicketingEnabled() bool {
	return s.Before != nil && s.Before["ticketing"] != true && s.Event["ticketing"] == true
}

func (s *EventSync) SyncTickets(ctx context.Context, db *mongo.Database, w EventLifecycleWork) error {
	if s.Published && !s.TicketingEnabled() {
		return nil
	}
	if err := reconcileParticipation(ctx, db, s.ID, nil); err != nil {
		return err
	}
	return w.Refresh(ctx, db, s.ID)
}

func (s *EventSync) Canonical(ctx context.Context, db *mongo.Database) (bson.M, bson.M, bson.M, error) {
	snapshot, err := JoinSnapshot(ctx, db, s.ID)
	if err != nil || s.Unchanged {
		return s.Event, s.Event, snapshot, err
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": s.ID})
	if err != nil || len(rows) == 0 {
		return s.Event, s.Event, snapshot, err
	}
	return rows[0], preferredListRows(rows)[0], snapshot, nil
}

func (s *EventSync) Audience(snapshot bson.M) []string {
	var recipients []string
	for _, key := range []string{"acceptedMemberUserIds", "pendingMemberUserIds", "invitedMemberUserIds", "pendingRequestMemberUserIds"} {
		ids, _ := snapshot[key].([]string)
		recipients = append(recipients, ids...)
	}
	return slices.DeleteFunc(util.DistinctIDs(append(recipients, s.Assigned...)), func(uid string) bool { return uid == s.Actor })
}

func (s *EventSync) Tags(q *dto.EventSyncRequest) map[string]string {
	tags := map[string]string{}
	if city := cmp.Or(listParam(q.CreatorCity), listParam(q.Location)); city != "" {
		tags["city"] = city
	}
	if q.Topics != nil {
		if topic := util.FirstNonBlank((*q.Topics)...); topic != "" {
			tags["topic"] = topic
		}
	}
	kind := listParam(q.EventType)
	switch {
	case q.Generated != nil && *q.Generated:
		kind = "Random"
	case strings.Contains(strings.ToLower(kind), "tournament"):
		kind = "Tournament"
	case strings.Contains(strings.ToLower(kind), "recurring") || listParam(q.Frequency) != "":
		kind = "Recurring"
	case q.SlotsEnabled != nil && *q.SlotsEnabled || q.SlotTemplates != nil && len(*q.SlotTemplates) > 0:
		kind = "Multi-slot"
	}
	tags["eventType"] = cmp.Or(kind, "Organized")
	return tags
}
