package service

import (
	"cmp"
	"context"
	"maps"
	"slices"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/mapper"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func assignmentSubject(ctx context.Context, db *mongo.Database, user bson.M, owner, sub, target string) (bson.M, int) {
	actor := field(user, "userId")
	event := AuthorizationEventID(owner, sub)
	if actor == "" || event == "" {
		return nil, 403
	}
	allowed := false
	var err error
	if actor == target {
		allowed, err = access.EventMemberAllowed(ctx, db, "resource.assign.submit", event, user)
		if err != nil {
			return nil, 503
		}
	}
	if !allowed {
		allowed, err = access.EventMemberAllowed(ctx, db, "resource.assign.manage", event, user)
		if err != nil {
			return nil, 503
		}
		if !allowed {
			return nil, 403
		}
	}
	subject := user
	if actor != target {
		profiles, err := memberProfiles(ctx, db, []string{target}, bson.M{"accountUserId": 1, "workspaceGroupId": 1, "profileStatus": 1, "status": 1})
		if err != nil {
			return nil, 503
		}
		subject = profiles[target]
	}
	if code := resourceAccess(ctx, db, subject, owner, sub); code != 200 {
		return nil, code
	}
	if root, group, found := strings.Cut(owner, ":"+sub+":"); found && root != "" && group != "" {
		for _, uid := range util.DistinctIDs([]string{actor, target}) {
			if code := requireResourceGroupMember(ctx, db, owner, sub, uid); code != 200 {
				return nil, code
			}
		}
	}
	return subject, 200
}

func assignmentRecord(q dto.ActivitySubEventResourceState, now string) bson.M {
	nullable := func(s string) any {
		if s == "" {
			return nil
		}
		return s
	}
	count := func(v *int) int {
		if v == nil {
			return 0
		}
		return max(0, *v)
	}
	assignments, settings, supplies := bson.M{}, bson.M{}, bson.M{}
	for k, raw := range q.AssetAssignmentIDs {
		ids := bson.A{}
		for _, id := range util.DistinctIDs(raw) {
			ids = append(ids, id)
		}
		if len(ids) > 0 {
			assignments[strings.TrimSpace(k)] = ids
		}
	}
	for k, group := range q.AssetSettingsByType {
		values := bson.M{}
		for key, v := range group {
			id := strings.TrimSpace(key)
			if id == "" {
				continue
			}
			routes := bson.A{}
			for _, s := range util.DistinctIDs(v.Routes) {
				routes = append(routes, s)
			}
			enabled := len(routes) > 0
			if v.RouteEnabled != nil {
				enabled = *v.RouteEnabled
			}
			values[id] = bson.M{"capacityMin": count(v.CapacityMin), "capacityMax": count(v.CapacityMax), "quantity": count(v.Quantity), "addedByUserId": nullable(listParam(v.AddedByUserID)), "routeEnabled": enabled, "routes": routes}
		}
		if len(values) > 0 {
			settings[strings.TrimSpace(k)] = values
		}
	}
	for key, items := range q.SupplyContributionEntriesByAssetID {
		id := strings.TrimSpace(key)
		if id == "" || len(items) == 0 {
			continue
		}
		entries := bson.A{}
		for _, item := range items {
			entryID := strings.TrimSpace(item.ID)
			if entryID == "" {
				entryID = util.UUID()
			}
			entries = append(entries, bson.M{"_id": entryID, "userId": nullable(strings.TrimSpace(item.UserID)), "quantity": max(0, item.Quantity), "addedAtIso": cmp.Or(strings.TrimSpace(item.AddedAtISO), now)})
		}
		supplies[id] = entries
	}
	return bson.M{"ownerId": strings.TrimSpace(q.OwnerID), "subEventId": strings.TrimSpace(q.SubEventID), "assetOwnerUserId": strings.TrimSpace(q.AssetOwnerUserID), "assetAssignmentIds": assignments, "assetSettingsByType": settings, "supplyContributionEntriesByAssetId": supplies}
}

func (c ResourceChanges) Replace(ctx context.Context, user bson.M, q dto.ActivitySubEventResourceState) (*dto.ActivitySubEventResourceState, int) {
	now := util.ISO(time.Now())
	record := assignmentRecord(q, now)
	owner, sub, target := field(record, "ownerId"), field(record, "subEventId"), field(record, "assetOwnerUserId")
	if owner == "" || sub == "" || target == "" {
		return nil, 200
	}
	actor := field(user, "userId")
	subject, code := assignmentSubject(ctx, c.DB, user, owner, sub, target)
	if code != 200 {
		return nil, code
	}
	rows, err := store.Find[bson.M](ctx, c.DB.Collection("activityResources"), resourceScope(owner, sub))
	if err != nil {
		return nil, 503
	}
	cards, err := c.Assignable(ctx, c.DB, subject, owner, sub, ReferencedAssetIDs(record))
	if err != nil {
		return nil, 503
	}
	eligible := map[string]bool{}
	for _, card := range cards {
		eligible[card.ID] = true
	}
	supplies := resourceMap(record, "supplyContributionEntriesByAssetId")
	filterResourceAssets(record, func(id string) bool { return eligible[id] })
	// A participant can contribute to supplies another participant has assigned.
	var previous bson.M
	for _, row := range rows {
		if field(row, "assetOwnerUserId") == target {
			previous = row
		}
		for _, id := range accounts.ProfileStrings(resourceMap(row, "assetAssignmentIds")["Supplies"]) {
			eligible[id] = true
		}
	}
	maps.DeleteFunc(supplies, func(id string, _ any) bool { return !eligible[id] })
	record["supplyContributionEntriesByAssetId"] = supplies
	before := resourceMap(previous, "assetAssignmentIds")
	removed, valid := assignmentRemovals(record, before, previous)
	if !valid {
		return nil, 409
	}
	changes, valid := supplyChanges(previous, record)
	if !valid {
		return nil, 409
	}
	ended := make([]string, 0, len(removed))
	for _, item := range removed {
		id, kind := item[0], item[1]
		if resourceManager(previous, kind, id) != actor {
			return nil, 403
		}
		ended = append(ended, id)
	}
	if previous != nil {
		record["_id"] = previous["_id"]
		record["updatedDate"] = previous["updatedDate"]
	}
	record["syncKey"] = field(previous, "syncKey")
	if record["syncKey"] == "" {
		record["syncKey"] = util.UUID()
	}
	record["recordId"] = field(previous, "recordId")
	if record["recordId"] == "" {
		record["recordId"] = target + ":" + owner + ":" + sub + ":" + util.UUID()
	}
	record["ownerKey"] = target + ":" + owner
	record["status"] = "A"
	record["createdDate"] = cmp.Or(field(previous, "createdDate"), now)
	record["createdUser"] = field(previous, "createdUser")
	if previous == nil {
		record["createdUser"] = target
	}
	titles := map[string]string{}
	for _, card := range cards {
		titles[card.ID] = card.Title
	}
	refs, excluded, err := resourceDetails(ctx, c.DB, slices.Collect(maps.Keys(titles)))
	if err != nil {
		return nil, 503
	}
	group, err := writeResourceSnapshot(ctx, c.DB, record, resourceMetrics(record, refs, excluded), actor, now, previous != nil, true)
	if err != nil {
		return nil, 503
	}
	totals, err := updateResourceCounters(ctx, c.DB, owner, sub)
	if err != nil {
		return nil, 503
	}
	if err = notifySupplies(ctx, c.DB, c.Outbox, changes, record, actor, titles); err != nil {
		return nil, 503
	}
	if err = notifyRemovedAssets(ctx, c.DB, c.Outbox, record, removed, actor, now); err != nil {
		return nil, 503
	}
	if len(ended) > 0 {
		if err = c.DeleteRequests(ctx, target, util.DistinctIDs(ended), owner, sub, actor, now); err != nil {
			return nil, 503
		}
	}
	if err = refreshEventMembers(ctx, c.DB, owner, true); err != nil {
		return nil, 503
	}
	if len(totals) == 0 {
		totals = group
	}
	record["resourceMetricsByType"] = totals
	result := mapper.ResourceState(record, cards)
	return &result, 200
}

type supplyNotice struct {
	asset, entry, contributor, action string
	quantity                          int
}

func supplyChanges(before, after bson.M) ([]supplyNotice, bool) {
	changes := []supplyNotice{}
	old := accounts.ProfileStrings(resourceMap(before, "assetAssignmentIds")["Supplies"])
	for _, id := range accounts.ProfileStrings(resourceMap(after, "assetAssignmentIds")["Supplies"]) {
		if !slices.Contains(old, id) {
			changes = append(changes, supplyNotice{asset: id})
		}
	}
	diff := func(from, to bson.M, action string) bool {
		for asset, raw := range resourceMap(to, "supplyContributionEntriesByAssetId") {
			oldEntries, _ := resourceMap(from, "supplyContributionEntriesByAssetId")[asset].(bson.A)
			previous := make(map[string]string, len(oldEntries))
			for _, v := range oldEntries {
				if row, ok := v.(bson.M); ok {
					previous[cmp.Or(field(row, "id"), memberID(row))] = field(row, "userId")
				}
			}
			entries, _ := raw.(bson.A)
			for _, v := range entries {
				row, ok := v.(bson.M)
				if !ok {
					continue
				}
				item := mapper.ResourceContribution(row)
				if prior, found := previous[item.ID]; found {
					if prior != item.UserID {
						return false
					}
				} else if item.ID != "" && item.Quantity > 0 {
					changes = append(changes, supplyNotice{asset: asset, entry: item.ID, contributor: item.UserID, action: action, quantity: item.Quantity})
				}
			}
		}
		return true
	}
	valid := diff(before, after, "added") && diff(after, before, "removed")
	return changes, valid
}

func notifySupplies(ctx context.Context, db *mongo.Database, outbox notify.NotificationDelivery, changes []supplyNotice, after bson.M, actor string, titles map[string]string) error {
	if len(changes) == 0 {
		return nil
	}
	owner, sub := field(after, "ownerId"), field(after, "subEventId")
	users, err := resourceParticipants(ctx, db, owner, sub)
	if err != nil {
		return err
	}
	users = slices.DeleteFunc(util.DistinctIDs(users), func(uid string) bool { return uid == actor })
	if len(users) == 0 {
		return nil
	}
	eventID := AuthorizationEventID(owner, sub)
	event, err := resourceEvent(ctx, db, eventID)
	if err != nil {
		return err
	}
	const logo = "/assets/logo/heart.webp"
	for _, v := range changes {
		title := cmp.Or(titles[v.asset], "Supplies")
		payload := map[string]string{"eventId": eventID, "eventTitle": cmp.Or(field(event, "title"), "Event"), "ownerId": owner, "subEventId": sub, "assetId": v.asset, "assetTitle": title, "resourceType": "Supplies", "notification_tone": "info"}
		kind, headline, body := "event-supplies-open", "Supplies requested", "Contributions open · "+title
		suffix := owner + "-" + sub + "-" + v.asset
		if v.action != "" {
			quantity := strconv.Itoa(v.quantity)
			kind = "event-supplies-contribution-" + v.action
			headline = "Supplies contribution " + v.action
			body = quantity + " " + v.action + " · " + title
			suffix += "-" + v.entry
			payload["contributionEntryId"], payload["contributorUserId"], payload["quantity"] = v.entry, cmp.Or(v.contributor, actor), quantity
		}
		_, err := outbox.Enqueue(ctx, notify.NotificationIntent{Type: kind, EntityType: "event", EntityID: eventID, RecipientScope: "event-resource-participants", RecipientUserIDs: users, Title: headline, Body: body, ClickURL: "/game", IconURL: cmp.Or(field(event, "imageUrl"), logo), BadgeURL: logo, Tag: kind + "-" + suffix, Payload: payload, CreatedUser: actor})
		if err != nil {
			return err
		}
	}
	return nil
}
