use crate::{
    common::dto::shared_dtos as shared,
    domain::{
        assets::dto::assets_dtos::AssetDetail,
        events::dto::activity_resource_dtos::ActivitySubEventResourceState,
    },
};
use mongodb::bson::{Bson, Document};
use myscoutee_base::{common::distinct_ids, domain::accounts::count};

pub fn empty_resource_state(owner: &str, sub: &str, uid: &str) -> ActivitySubEventResourceState {
    ActivitySubEventResourceState {
        owner_id: owner.into(),
        sub_event_id: sub.into(),
        asset_owner_user_id: uid.into(),
        ..Default::default()
    }
}

fn text<'a>(row: &'a Document, key: &str) -> &'a str {
    row.get_str(key).unwrap_or_default().trim()
}

pub fn resource_contribution(row: &Document) -> shared::SubEventSupplyContributionEntry {
    let mut id = text(row, "id").to_owned();
    if id.is_empty() {
        id = row
            .get_object_id("_id")
            .map(|v| v.to_hex())
            .unwrap_or_else(|_| text(row, "_id").to_owned())
    }
    shared::SubEventSupplyContributionEntry {
        id,
        user_id: text(row, "userId").to_owned(),
        quantity: count(row, "quantity"),
        added_at_iso: text(row, "addedAtIso").to_owned(),
        ..Default::default()
    }
}

pub(crate) fn entries<'a>(
    record: &'a Document,
    key: &str,
) -> impl Iterator<Item = (&'a String, &'a Bson)> {
    record.get_document(key).into_iter().flat_map(|m| m.iter())
}

pub fn resource_state(
    row: &Document,
    cards: impl IntoIterator<Item = AssetDetail>,
) -> ActivitySubEventResourceState {
    let mut d = empty_resource_state(
        text(row, "ownerId"),
        text(row, "subEventId"),
        text(row, "assetOwnerUserId"),
    );
    for card in cards {
        d.fallback_asset_cards_by_type
            .entry(card.r#type.clone().unwrap_or_default())
            .or_default()
            .push(card)
    }
    for (k, v) in entries(row, "assetAssignmentIds") {
        let ids = distinct_ids(v.as_array().into_iter().flatten().filter_map(Bson::as_str));
        if !k.trim().is_empty() && !ids.is_empty() {
            d.asset_assignment_ids.insert(k.trim().to_owned(), ids);
        }
    }
    for (k, v) in entries(row, "assetSettingsByType") {
        let kind = k.trim();
        if kind.is_empty() {
            continue;
        }
        let Some(values) = v.as_document() else {
            continue;
        };
        for (key, raw) in values {
            let id = key.trim();
            if id.is_empty() {
                continue;
            }
            let Some(m) = raw.as_document() else { continue };
            let routes: Vec<String> = m
                .get_array("routes")
                .into_iter()
                .flatten()
                .filter_map(Bson::as_str)
                .map(str::to_owned)
                .collect();
            let enabled = m
                .get_bool("routeEnabled")
                .unwrap_or_else(|_| routes.iter().any(|r| !r.trim().is_empty()));
            d.asset_settings_by_type
                .entry(kind.to_owned())
                .or_default()
                .insert(
                    id.to_owned(),
                    shared::SubEventAssignedAssetSettings {
                        capacity_min: Some(count(m, "capacityMin")),
                        capacity_max: Some(count(m, "capacityMax")),
                        quantity: Some(count(m, "quantity")),
                        added_by_user_id: Some(text(m, "addedByUserId").into()),
                        route_enabled: Some(enabled),
                        routes,
                    },
                );
        }
    }
    for (k, v) in entries(row, "supplyContributionEntriesByAssetId") {
        let id = k.trim();
        if id.is_empty() {
            continue;
        }
        let items: Vec<_> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document)
            .map(resource_contribution)
            .collect();
        if !items.is_empty() {
            d.supply_contribution_entries_by_asset_id
                .insert(id.to_owned(), items);
        }
    }
    for (k, v) in entries(row, "resourceMetricsByType") {
        let kind = k.trim();
        if kind.is_empty() {
            continue;
        }
        let Some(m) = v.as_document() else { continue };
        let capacity_min = count(m, "capacityMin");
        d.resource_metrics_by_type.insert(
            kind.to_owned(),
            shared::SubEventResourceMetric {
                accepted: count(m, "accepted"),
                pending: count(m, "pending"),
                capacity_min,
                capacity_max: count(m, "capacityMax").max(capacity_min),
            },
        );
    }
    d
}
