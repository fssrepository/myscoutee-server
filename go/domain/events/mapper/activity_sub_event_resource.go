package mapper

import (
	"cmp"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"strings"
)

func EmptyResourceState(owner, sub, uid string) dto.ActivitySubEventResourceState {
	return dto.ActivitySubEventResourceState{OwnerID: owner, SubEventID: sub, AssetOwnerUserID: uid,
		AssetAssignmentIDs: map[string][]string{}, AssetSettingsByType: map[string]map[string]shared.SubEventAssignedAssetSettings{},
		SupplyContributionEntriesByAssetID: map[string][]shared.SubEventSupplyContributionEntry{}, FallbackAssetCardsByType: map[string][]assets.AssetDetail{}, ResourceMetricsByType: map[string]shared.SubEventResourceMetric{}}
}

func ResourceContribution(row bson.M) shared.SubEventSupplyContributionEntry {
	id := resourceText(row, "_id")
	if oid, ok := row["_id"].(bson.ObjectID); ok {
		id = oid.Hex()
	}
	return shared.SubEventSupplyContributionEntry{ID: cmp.Or(resourceText(row, "id"), id), UserID: resourceText(row, "userId"), Quantity: accounts.Count(row["quantity"]), AddedAtISO: resourceText(row, "addedAtIso")}
}

func resourceText(row bson.M, key string) string {
	s, _ := row[key].(string)
	return strings.TrimSpace(s)
}

func ResourceState(row bson.M, cards []assets.AssetDetail) dto.ActivitySubEventResourceState {
	d := EmptyResourceState(resourceText(row, "ownerId"), resourceText(row, "subEventId"), resourceText(row, "assetOwnerUserId"))
	for _, card := range cards {
		kind := ""
		if card.Type != nil {
			kind = *card.Type
		}
		d.FallbackAssetCardsByType[kind] = append(d.FallbackAssetCardsByType[kind], card)
	}
	entries := func(key string) bson.M { m, _ := row[key].(bson.M); return m }
	for k, raw := range entries("assetAssignmentIds") {
		kind := strings.TrimSpace(k)
		if ids := cardMemberIDs(raw); kind != "" && len(ids) > 0 {
			d.AssetAssignmentIDs[kind] = ids
		}
	}
	for k, raw := range entries("assetSettingsByType") {
		kind := strings.TrimSpace(k)
		if kind == "" {
			continue
		}
		values, _ := raw.(bson.M)
		settings := map[string]shared.SubEventAssignedAssetSettings{}
		for key, v := range values {
			id := strings.TrimSpace(key)
			m, ok := v.(bson.M)
			if !ok || id == "" {
				continue
			}
			routes := []string{}
			enabled := false
			rawRoutes, _ := m["routes"].(bson.A)
			for _, val := range rawRoutes {
				if s, ok := val.(string); ok {
					routes = append(routes, s)
					enabled = enabled || strings.TrimSpace(s) != ""
				}
			}
			if value, ok := m["routeEnabled"].(bool); ok {
				enabled = value
			}
			settings[id] = shared.SubEventAssignedAssetSettings{CapacityMin: new(accounts.Count(m["capacityMin"])), CapacityMax: new(accounts.Count(m["capacityMax"])), Quantity: new(accounts.Count(m["quantity"])), AddedByUserID: new(resourceText(m, "addedByUserId")), RouteEnabled: &enabled, Routes: routes}
		}
		if len(settings) > 0 {
			d.AssetSettingsByType[kind] = settings
		}
	}
	for k, raw := range entries("supplyContributionEntriesByAssetId") {
		id := strings.TrimSpace(k)
		if id == "" {
			continue
		}
		items, _ := raw.(bson.A)
		for _, v := range items {
			if m, ok := v.(bson.M); ok {
				d.SupplyContributionEntriesByAssetID[id] = append(d.SupplyContributionEntriesByAssetID[id], ResourceContribution(m))
			}
		}
	}
	for k, raw := range entries("resourceMetricsByType") {
		kind := strings.TrimSpace(k)
		m, ok := raw.(bson.M)
		if !ok || kind == "" {
			continue
		}
		low := accounts.Count(m["capacityMin"])
		d.ResourceMetricsByType[kind] = shared.SubEventResourceMetric{Accepted: accounts.Count(m["accepted"]), Pending: accounts.Count(m["pending"]), CapacityMin: low, CapacityMax: max(low, accounts.Count(m["capacityMax"]))}
	}
	return d
}
