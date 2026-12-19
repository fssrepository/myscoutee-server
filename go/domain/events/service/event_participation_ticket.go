package service

import (
	"cmp"
	"context"
	"reflect"
	"slices"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	data "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
)

type Snapshot struct{ Event, Credential bson.M }

func field(d bson.M, k string) string { s, _ := d[k].(string); return strings.TrimSpace(s) }

func TicketSnapshots(ctx context.Context, db *mongo.Database, holders []string) ([]Snapshot, error) {
	if len(holders) == 0 {
		return nil, nil
	}
	credentials, err := data.Find[bson.M](ctx, db.Collection("eventTickets"), bson.M{"holderUserId": bson.M{"$in": holders}, "status": "A"})
	if err != nil {
		return nil, err
	}
	active := map[string]bson.M{}
	ids := []string{}
	for _, ticket := range credentials {
		id := field(ticket, "eventId")
		if id != "" && field(ticket, "code") != "" && field(ticket, "holderUserId") != "" && active[id] == nil {
			active[id] = ticket
			ids = append(ids, id)
		}
	}
	if len(ids) == 0 {
		return nil, nil
	}
	events, err := data.Find[bson.M](ctx, db.Collection("events"), bson.M{
		"ownerUserId": bson.M{"$in": holders}, "sourceId": bson.M{"$in": ids}, "generated": bson.M{"$ne": true},
		"status": "A", "ticketing": true,
	})
	if err != nil {
		return nil, err
	}
	index := map[string]int{}
	out := []Snapshot{}
	for _, event := range events {
		id, owner := field(event, "sourceId"), field(event, "ownerUserId")
		if owner == "" || field(event, "cancelledAtIso") != "" || owner == field(event, "creatorUserId") || slices.Contains(accounts.ProfileStrings(event["admins"]), owner) {
			continue
		}
		snapshot := Snapshot{Event: event, Credential: active[id]}
		if i, ok := index[id]; ok {
			if util.SortableDate(field(event, "updatedDate")) >= util.SortableDate(field(out[i].Event, "updatedDate")) {
				out[i] = snapshot
			}
		} else {
			index[id] = len(out)
			out = append(out, snapshot)
		}
	}
	return out, nil
}

// SyncParticipation reconciles one participant's event copy and the event's physical tickets.
func SyncParticipation(ctx context.Context, db *mongo.Database, id, uid string) error {
	if id == "" || uid == "" {
		return nil
	}
	return reconcileParticipation(ctx, db, id, &uid)
}

func reconcileParticipation(ctx context.Context, db *mongo.Database, id string, only *string) error {
	candidates := map[string]bool{}
	if only != nil {
		candidates[*only] = true
	}
	events := db.Collection("events")
	rows, err := data.Find[bson.M](ctx, events, bson.M{"sourceId": id}, options.Find().SetProjection(bson.M{"ownerUserId": 1, "creatorUserId": 1, "updatedDate": 1}))
	if err != nil || len(rows) == 0 {
		return err
	}
	var preferred bson.M
	canonical := false
	for _, row := range rows {
		if only == nil {
			candidates[field(row, "ownerUserId")] = true
		}
		own := field(row, "ownerUserId") != "" && field(row, "ownerUserId") == field(row, "creatorUserId")
		if preferred == nil || own && !canonical || own == canonical && util.SortableDate(field(row, "updatedDate")) >= util.SortableDate(field(preferred, "updatedDate")) {
			preferred, canonical = row, own
		}
	}
	var source bson.M
	if err = events.FindOne(ctx, bson.M{"_id": data.MongoID(memberID(preferred))}).Decode(&source); err != nil {
		return err
	}
	members, err := data.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "event", "ownerId": id}, options.Find().SetProjection(bson.M{"userId": 1, "status": 1}))
	if err != nil {
		return err
	}
	accepted, pending := map[string]bool{}, map[string]bool{}
	for _, m := range members {
		key := field(m, "userId")
		if key == "" {
			continue
		}
		switch field(m, "status") {
		case "deleted", "removed", "suppressed", "disqualified":
			continue
		case "pending":
			pending[key] = true
		default:
			accepted[key] = true
		}
	}
	creator := field(source, "creatorUserId")
	if creator != "" {
		accepted[creator] = true
		delete(pending, creator)
	}
	now := util.ISO(time.Now())
	if only == nil {
		for key := range accepted {
			candidates[key] = true
		}
	}
	for uid := range candidates {
		if uid == "" || creator == uid {
			continue
		}
		eligible := accepted[uid] && !ticketAdmin(source, uid) && source["ticketing"] == true && ticketActive(source)
		if err = reconcileOverlay(ctx, db, source, uid, eligible, len(accepted), len(pending), now); err != nil {
			return err
		}
	}
	return synchronizeTickets(ctx, db, source, accepted, now)
}

func reconcileOverlay(ctx context.Context, db *mongo.Database, source bson.M, uid string, eligible bool, accepted, pending int, now string) error {
	events := db.Collection("events")
	identity := bson.M{"sourceId": source["sourceId"], "ownerUserId": uid}
	var old bson.M
	err := events.FindOne(ctx, identity).Decode(&old)
	if err != nil && err != mongo.ErrNoDocuments {
		return err
	}
	if old == nil && !eligible {
		return nil
	}
	patch := bson.M{"ticketing": eligible, "approvalRequired": eligible && source["approvalRequired"] == true}
	actor := uid
	if eligible || StoredStatus(old) != "T" || field(old, "statusBeforeSuppression") == "" || StoredStatus(source) == "T" {
		overlayFields(patch, source, old, uid, accepted, pending, now)
		actor = cmp.Or(field(source, "updatedUser"), field(old, "updatedUser"), uid)
	}
	if old != nil {
		changed := false
		for key, value := range patch {
			switch key {
			case "admins", "paymentDeadlineEnabled", "paymentDeadlineHours", "mingleConfiguration":
				continue
			case "unread", "activity", "acceptedMembers", "pendingMembers":
				if accounts.Count(old[key]) == accounts.Count(value) {
					continue
				}
			case "topics":
				if slices.Equal(accounts.ProfileStrings(old[key]), value.([]string)) {
					continue
				}
			}
			if !reflect.DeepEqual(old[key], value) {
				changed = true
				break
			}
		}
		if !changed {
			return nil
		}
		identity["_id"] = data.MongoID(memberID(old))
	}
	// Java assigns the workspace from the creator in its before-convert listener.
	if creator := field(source, "creatorUserId"); creator != "" {
		var owner bson.M
		err = db.Collection("users").FindOne(ctx, bson.M{"userId": creator}, options.FindOne().SetProjection(bson.M{"workspaceGroupId": 1})).Decode(&owner)
		if err != nil && err != mongo.ErrNoDocuments {
			return err
		}
		patch["workspaceGroupId"] = owner["workspaceGroupId"]
	}
	patch["updatedDate"], patch["updatedUser"] = now, actor
	update := bson.M{"$set": patch}
	if old == nil {
		init := bson.M{"subEventsEnabled": true}
		for _, k := range strings.Fields("lifecycleWork refundEligibleUserIds feedbackOwnEventCounterUserIds policies slotTemplates upcomingSlots acceptedMemberUserIds pendingMemberUserIds invitedMemberUserIds pendingRequestMemberUserIds subEventDefinitions") {
			init[k] = bson.A{}
		}
		update["$setOnInsert"] = init
	}
	_, err = events.UpdateOne(ctx, identity, update, options.UpdateOne().SetUpsert(old == nil))
	return err
}

func overlayFields(patch, source, old bson.M, uid string, accepted, pending int, now string) {
	patch["syncKey"] = field(old, "syncKey")
	if patch["syncKey"] == "" {
		patch["syncKey"] = util.UUID()
	}
	for _, k := range strings.Fields("avatar title subtitle timeframe creatorName creatorInitials creatorGender creatorCity visibility blindMode imageUrl sourceLink location frequency") {
		patch[k] = field(source, k)
	}
	for _, k := range strings.Fields("creatorUserId expired locationCoordinates locationGeo capacityMin capacityMax capacityTotal paymentDeadlineHours paymentDeadlineEnabled pricing mingleConfiguration rating boost affinity") {
		patch[k] = source[k]
	}
	for _, k := range []string{"admins", "subEvents"} {
		items, _ := source[k].(bson.A)
		if items == nil {
			items = bson.A{}
		}
		patch[k] = items
	}
	for _, k := range []string{"inviter", "startAtIso", "endAtIso"} {
		v := field(source, k)
		if k == "endAtIso" && v == "" {
			v = field(source, "startAtIso")
		}
		patch[k] = nil
		if v != "" {
			patch[k] = v
		}
	}
	patch["status"], patch["trashedAtIso"] = "DR", nil
	switch StoredStatus(source) {
	case "A":
		patch["status"] = "A"
	case "T":
		patch["status"] = "T"
		if stamp := cmp.Or(field(source, "trashedAtIso"), field(old, "trashedAtIso"), field(source, "updatedDate")); stamp != "" {
			patch["trashedAtIso"] = stamp
		}
	}
	patch["distanceKm"] = nil
	patch["mode"] = "Casual"
	for _, mode := range []string{"Tournament", "Mingle"} {
		if strings.EqualFold(field(source, "mode"), mode) {
			patch["mode"] = mode
		}
	}
	patch["autoInviter"] = source["autoInviter"] == true
	patch["unread"] = max(0, accounts.Count(old["unread"]))
	patch["activity"] = max(0, accounts.Count(source["activity"]))
	patch["acceptedMembers"] = max(accepted, accounts.Count(source["acceptedMembers"]))
	patch["pendingMembers"] = max(pending, accounts.Count(source["pendingMembers"]))
	patch["topics"] = accounts.ProfileStrings(source["topics"])
	patch["createdDate"] = cmp.Or(field(old, "createdDate"), now)
	patch["createdUser"] = uid
	if old != nil {
		patch["createdUser"] = field(old, "createdUser")
	}
}
