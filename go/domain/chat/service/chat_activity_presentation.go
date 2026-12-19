package service

import (
	"cmp"
	"context"
	"maps"
	"slices"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/api"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	chats "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	eventmapper "github.com/fssrepository/myscoutee-server/go/domain/events/mapper"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
)

type metricKey struct{ viewer, owner, sub string }
type activityData struct {
	members   map[[2]string][]bson.M
	resources map[metricKey][]bson.M
	assets    map[[2]string]bson.M
	stages    map[[2]string]bson.M
	events    map[[2]string]bson.M
}

// Only the selected page is enriched. The base mapper resolves member summaries in one pass afterwards.
func PresentPage(ctx context.Context, db *mongo.Database, records []api.Chat) (map[string]chats.PageDetails, error) {
	parts := make([]chatOwnerParts, len(records))
	owners := map[string][]string{}
	var eventIDs, viewers, resourceIDs []string
	for i := range records {
		chat := &records[i]
		key := ownerParts(chat)
		parts[i] = key
		if key.kind == "" || chat.OwnerID == "" {
			continue
		}
		owners[key.kind] = append(owners[key.kind], chat.OwnerID)
		if key.kind != "event" {
			eventIDs = append(eventIDs, key.event)
			if key.sub != "" {
				resourceIDs = append(resourceIDs, key.event, chat.OwnerID)
				viewers = append(viewers, chat.OwnerUserID)
			}
		}
	}
	if len(owners) == 0 {
		return nil, nil
	}
	data, err := loadActivityData(ctx, db, owners, util.DistinctIDs(eventIDs), util.DistinctIDs(viewers), util.DistinctIDs(resourceIDs))
	if err != nil {
		return nil, err
	}
	result := map[string]chats.PageDetails{}
	for i, key := range parts {
		chat := &records[i]
		if key.kind == "" || chat.OwnerID == "" {
			continue
		}
		var ids []string
		accepted, pending := 0, 0
		for _, row := range data.members[[2]string{key.kind, chat.OwnerID}] {
			switch strings.ToLower(mapper.Text(row, "status")) {
			case "accepted":
				accepted++
				ids = append(ids, mapper.Text(row, "userId"))
			case "pending":
				pending++
			}
		}
		chat.MemberIDs = util.DistinctIDs(ids)
		metrics := data.metrics(chat, key, accepted, pending)
		navigation, err := data.navigation(chat, key, accepted, pending)
		if err != nil {
			return nil, err
		}
		result[chat.ChatID] = chats.PageDetails{Metrics: metrics, NavigationContext: navigation}
	}
	return result, nil
}

func loadActivityData(ctx context.Context, db *mongo.Database, owners map[string][]string, eventIDs, viewers, resourceIDs []string) (activityData, error) {
	data := activityData{members: map[[2]string][]bson.M{}, resources: map[metricKey][]bson.M{}, assets: map[[2]string]bson.M{}, stages: map[[2]string]bson.M{}, events: map[[2]string]bson.M{}}
	t := mapper.Text
	for kind, ids := range owners {
		rows, err := events.MembersByOwners(ctx, db, kind, util.DistinctIDs(ids))
		if err != nil {
			return data, err
		}
		for _, row := range rows {
			key := [2]string{kind, t(row, "ownerId")}
			data.members[key] = append(data.members[key], row)
		}
	}
	resources, err := events.ResourcesForOwners(ctx, db, viewers, resourceIDs)
	if err != nil {
		return data, err
	}
	var assetIDs []string
	for _, row := range resources {
		key := metricKey{t(row, "assetOwnerUserId"), t(row, "ownerId"), t(row, "subEventId")}
		data.resources[key] = append(data.resources[key], row)
		assignments, _ := row["assetAssignmentIds"].(bson.M)
		for _, ids := range assignments {
			assetIDs = append(assetIDs, accounts.ProfileStrings(ids)...)
		}
	}
	assetRows, err := assets.FindByOwnersAndIDs(ctx, db, viewers, util.DistinctIDs(assetIDs))
	if err != nil {
		return data, err
	}
	for _, row := range assetRows {
		data.assets[[2]string{t(row, "ownerUserId"), t(row, "assetId")}] = row
	}
	stages, err := events.StagesForOwners(ctx, db, resourceIDs)
	if err != nil {
		return data, err
	}
	for _, row := range stages {
		data.stages[[2]string{t(row, "ownerId"), t(row, "subEventId")}] = row
	}
	navigation, err := events.ChatNavigationEvents(ctx, db, eventIDs)
	if err != nil {
		return data, err
	}
	for _, row := range navigation {
		fallback := [2]string{"", t(row, "sourceId")}
		if data.events[fallback] == nil {
			data.events[fallback] = row
		}
		if owner := t(row, "ownerUserId"); owner != "" {
			data.events[[2]string{owner, fallback[1]}] = row
		}
	}
	return data, nil
}

func metricBucket(accepted, pending, minimum, maximum int) bson.M {
	return bson.M{"accepted": accepted, "pending": pending, "capacityMin": minimum, "capacityMax": max(minimum, maximum, accepted+pending)}
}

func (d activityData) metrics(chat *api.Chat, key chatOwnerParts, accepted, pending int) bson.M {
	result := bson.M{"members": metricBucket(accepted, pending, 0, 0), "transport": nil, "accommodation": nil, "supplies": nil, "groupsCount": nil, "pendingTotal": pending}
	if key.sub == "" {
		return result
	}
	owners := []string{chat.OwnerID}
	if key.kind != "group" && key.event != "" {
		owners = []string{key.event, chat.OwnerID}
	}
	unique := map[string]bson.M{}
	for _, owner := range owners {
		for _, row := range d.resources[metricKey{chat.OwnerUserID, owner, key.sub}] {
			id := cmp.Or(mapper.Text(row, "recordId"), mapper.Text(row, "_id"), owner)
			if oid, ok := row["_id"].(bson.ObjectID); ok && mapper.Text(row, "recordId") == "" {
				id = oid.Hex()
			}
			unique[id] = row
		}
	}
	for _, name := range []string{"Transport", "Accommodation", "Supplies"} {
		bucket := d.assetBucket(unique, name)
		result[strings.ToLower(name)] = bucket
		pending += accounts.Count(bucket["pending"])
	}
	for _, owner := range []string{key.event, chat.OwnerID} {
		if row := d.stages[[2]string{owner, key.sub}]; row != nil {
			result["groupsCount"] = accounts.Count(row["groupsCount"])
			break
		}
	}
	result["pendingTotal"] = pending
	return result
}

func (d activityData) assetBucket(resources map[string]bson.M, kind string) bson.M {
	accepted, pending, minimum, maximum := 0, 0, 0, 0
	for _, row := range resources {
		all, _ := row["assetSettingsByType"].(bson.M)
		settings, _ := all[kind].(bson.M)
		assignments, _ := row["assetAssignmentIds"].(bson.M)
		ids := accounts.ProfileStrings(assignments[kind])
		if len(ids) == 0 {
			ids = slices.Collect(maps.Keys(settings))
		}
		for _, id := range ids {
			setting, _ := settings[id].(bson.M)
			minimum += accounts.Count(setting["capacityMin"])
			asset := d.assets[[2]string{mapper.Text(row, "assetOwnerUserId"), id}]
			if setting["capacityMax"] != nil {
				maximum += accounts.Count(setting["capacityMax"])
			} else {
				maximum += accounts.Count(asset["capacityTotal"])
			}
			if kind == "Supplies" {
				supply, _ := row["supplyContributionEntriesByAssetId"].(bson.M)
				entries, _ := supply[id].(bson.A)
				for _, v := range entries {
					entry, _ := v.(bson.M)
					accepted += accounts.Count(entry["quantity"])
				}
			} else {
				a, p := assetRequestCounts(asset, mapper.Text(row, "ownerId"), mapper.Text(row, "subEventId"))
				accepted += a
				pending += p
			}
		}
	}
	return metricBucket(accepted, pending, minimum, maximum)
}

func assetRequestCounts(asset bson.M, owner, sub string) (int, int) {
	states := map[string]bool{}
	requests, _ := asset["requests"].(bson.A)
	for _, v := range requests {
		req, _ := v.(bson.M)
		booking, _ := req["booking"].(bson.M)
		if mapper.Text(booking, "eventId") != owner || mapper.Text(booking, "subEventId") != sub {
			continue
		}
		state := strings.ToLower(mapper.Text(req, "status"))
		id := cmp.Or(mapper.Text(req, "id"), mapper.Text(req, "_id"), mapper.Text(req, "userId"))
		if id != "" && (state == "accepted" || state == "pending") {
			states[id] = states[id] || state == "accepted"
		}
	}
	accepted := 0
	for _, ok := range states {
		if ok {
			accepted++
		}
	}
	return accepted, len(states) - accepted
}

func (d activityData) navigation(chat *api.Chat, key chatOwnerParts, accepted, pending int) (bson.M, error) {
	if key.event == "" || key.kind == "event" {
		return nil, nil
	}
	event := d.events[[2]string{chat.OwnerUserID, key.event}]
	if event == nil {
		event = d.events[[2]string{"", key.event}]
	}
	target := "events"
	if mapper.Text(event, "creatorUserId") == chat.OwnerUserID || slices.Contains(accounts.ProfileStrings(event["admins"]), chat.OwnerUserID) {
		target = "hosting"
	}
	entries, _ := event["subEvents"].(bson.A)
	for _, v := range entries {
		row, _ := v.(bson.M)
		if mapper.Text(row, "id") != key.sub {
			continue
		}
		item, err := eventmapper.SubEventItem(row)
		if err != nil {
			return nil, err
		}
		var group bson.M
		if key.kind == "group" {
			groups, _ := row["groups"].(bson.A)
			for _, element := range groups {
				entry, _ := element.(bson.M)
				if mapper.Text(entry, "id") == key.group {
					group = bson.M{"id": key.group, "name": mapper.Text(entry, "name"), "source": mapper.Text(entry, "source"), "accepted": accepted, "pending": pending, "capacityMin": accounts.Count(entry["capacityMin"]), "capacityMax": accounts.Count(entry["capacityMax"])}
					break
				}
			}
		}
		return bson.M{"eventId": key.event, "eventTitle": mapper.Text(event, "title"), "eventTarget": target, "eventPendingMembers": accounts.Count(event["pendingMembers"]), "subEvent": item, "group": group}, nil
	}
	return nil, nil
}
