package service

import (
	"cmp"
	"context"
	"reflect"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func GeneratedSlot(row bson.M) bool {
	return row["generated"] == true || strings.EqualFold(memberText(row, "eventType"), "slot") || memberText(row, "parentEventId") != ""
}
func slotParent(row bson.M) bool {
	templates, _ := row["slotTemplates"].(bson.A)
	return row["slotsEnabled"] == true && !GeneratedSlot(row) && len(templates) > 0
}
func slotParentFull(slots bson.A) bool {
	for _, v := range slots {
		slot, _ := v.(bson.M)
		total := accounts.Count(slot["capacityTotal"])
		if total <= 0 || accounts.Count(slot["acceptedMembers"]) < total {
			return false
		}
	}
	return true
}

func slotOccurrence(parent, slot bson.M) bson.M {
	accepted := map[string]bool{}
	for _, id := range append(accounts.ProfileStrings(slot["acceptedMemberUserIds"]), accounts.ProfileStrings(parent["admins"])...) {
		accepted[id] = true
	}
	joined := len(accepted)
	if joined == 0 {
		joined = accounts.Count(slot["acceptedMembers"])
	}
	pending := accounts.Count(slot["pendingMembers"])
	if ids := util.DistinctIDs(accounts.ProfileStrings(slot["pendingMemberUserIds"])); len(ids) > 0 {
		pending = 0
		for _, id := range ids {
			if !accepted[id] {
				pending++
			}
		}
	}
	total := 0
	definitions, _ := slot["subEventDefinitions"].(bson.A)
	for _, v := range definitions {
		d, _ := v.(bson.M)
		n := accounts.Count(d["capacityMax"])
		if d["optional"] != true && n > 0 && (total == 0 || n < total) {
			total = n
		}
	}
	if total == 0 {
		total = accounts.Count(slot["capacityTotal"])
	}
	result := bson.M{"id": memberText(slot, "sourceId"), "parentEventId": memberText(parent, "sourceId"), "capacityTotal": int32(max(total, joined)), "acceptedMembers": int32(joined), "pendingMembers": int32(pending)}
	for _, key := range []string{"slotTemplateId", "title", "timeframe", "startAtIso", "endAtIso"} {
		result[key] = memberText(slot, key)
	}
	return result
}

func upcomingSlots(parent bson.M, rows []bson.M, now time.Time) bson.A {
	cutoff := now.Add(-time.Hour).UnixMilli()
	chosen := []bson.M{}
	positions := map[string]int{}
	canonical := func(row bson.M) bool {
		owner := memberText(row, "ownerUserId")
		return owner != "" && owner == memberText(row, "creatorUserId")
	}
	for _, row := range rows {
		id := memberText(row, "sourceId")
		if id == "" || memberText(row, "parentEventId") != parent["sourceId"] || StoredStatus(row) == "T" || util.SortableDate(memberText(row, "endAtIso")) < cutoff {
			continue
		}
		index, seen := positions[id]
		if !seen {
			positions[id] = len(chosen)
			chosen = append(chosen, row)
			continue
		}
		prior := chosen[index]
		a, b := canonical(row), canonical(prior)
		if a && !b || a == b && util.SortableDate(memberText(row, "updatedDate")) > util.SortableDate(memberText(prior, "updatedDate")) {
			chosen[index] = row
		}
	}
	slices.SortStableFunc(chosen, func(a, b bson.M) int {
		return cmp.Compare(util.SortableDate(memberText(a, "startAtIso")), util.SortableDate(memberText(b, "startAtIso")))
	})
	slots := bson.A{}
	for _, row := range chosen {
		slots = append(slots, slotOccurrence(parent, row))
	}
	return slots
}

func refreshEventSlots(ctx context.Context, db *mongo.Database, id string) error {
	events := db.Collection("events")
	projection := options.Find().SetProjection(bson.M{"sourceId": 1, "parentEventId": 1, "generated": 1, "eventType": 1, "admins": 1, "slotsEnabled": 1, "slotTemplates": 1, "capacityTotal": 1, "acceptedMembers": 1, "upcomingSlots": 1, "full": 1})
	changed, err := store.Find[bson.M](ctx, events, bson.M{"sourceId": id}, projection)
	if err != nil {
		return err
	}
	ids := []string{}
	for _, d := range changed {
		ids = append(ids, cmp.Or(memberText(d, "parentEventId"), id))
	}
	for _, source := range util.DistinctIDs(ids) {
		parents := changed
		if source != id {
			parents, err = store.Find[bson.M](ctx, events, bson.M{"sourceId": source}, projection)
			if err != nil {
				return err
			}
		}
		var slots bson.A
		for _, d := range parents {
			if GeneratedSlot(d) {
				continue
			}
			next := bson.A{}
			total := accounts.Count(d["capacityTotal"])
			full := total > 0 && accounts.Count(d["acceptedMembers"]) >= total
			if slotParent(d) {
				if slots == nil {
					rows, err := store.Find[bson.M](ctx, events, bson.M{"parentEventId": source}, options.Find().SetProjection(bson.M{"sourceId": 1, "parentEventId": 1, "ownerUserId": 1, "creatorUserId": 1, "updatedDate": 1, "status": 1, "slotTemplateId": 1, "title": 1, "timeframe": 1, "startAtIso": 1, "endAtIso": 1, "subEventDefinitions": 1, "capacityTotal": 1, "acceptedMembers": 1, "pendingMembers": 1, "acceptedMemberUserIds": 1, "pendingMemberUserIds": 1}))
					if err != nil {
						return err
					}
					slots = upcomingSlots(parents[len(parents)-1], rows, time.Now())
				}
				next = slots
				full = slotParentFull(slots)
			}
			previous, _ := d["upcomingSlots"].(bson.A)
			if (d["full"] == true) == full && (len(previous) == 0 && len(next) == 0 || reflect.DeepEqual(previous, next)) {
				continue
			}
			_, err = events.UpdateOne(ctx, bson.M{"_id": store.MongoID(memberID(d))}, bson.M{"$set": bson.M{"upcomingSlots": next, "full": full}})
			if err != nil {
				return err
			}
		}
	}
	return nil
}
