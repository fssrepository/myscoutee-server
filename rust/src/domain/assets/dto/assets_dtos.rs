use crate::common::dto::shared_dtos as shared;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct TicketRevision {
    pub id: Option<String>,
    pub revision: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketSync {
    pub order: Option<String>,
    pub limit: Option<i32>,
    pub known_items: Option<Vec<Option<TicketRevision>>>,
    pub loaded_tail: Option<TicketRevision>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketPage {
    pub page: Option<i32>,
    pub page_size: Option<i32>,
    pub order: Option<String>,
}

#[derive(Deserialize)]
pub struct TicketValidation {
    pub code: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AssetRequestMetrics {
    pub all_items: i64,
    pub active_items: i64,
    pub assigned_items: i64,
    pub borrowed_items: i64,
    pub pending_items: i64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AssetBorrowWindow {
    pub event_id: Option<String>,
    pub sub_event_id: Option<String>,
    pub start_at_iso: Option<String>,
    pub end_at_iso: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AssetDetail {
    pub id: String,
    pub r#type: Option<String>,
    pub title: String,
    pub subtitle: String,
    pub category: String,
    pub city: String,
    pub capacity_total: i64,
    pub quantity: i64,
    pub details: String,
    pub image_url: String,
    pub source_link: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub routes: Vec<String>,
    pub policies_enabled: bool,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub policies: Vec<shared::PolicyItem>,
    pub pricing: Option<shared::PricingConfig>,
    pub visibility: String,
    pub status: String,
    pub owner_user_id: Option<String>,
    pub owner_name: Option<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub requests: Vec<shared::AssetMemberRequest>,
    pub metrics: AssetRequestMetrics,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub menu_actions: Vec<String>,
    pub owner_released_at_iso: String,
    pub borrow_window: Option<AssetBorrowWindow>,
    pub owner_avatar_url: Option<String>,
    pub moderation_status: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Asset {
    pub id: String,
    pub r#type: Option<String>,
    pub title: String,
    pub subtitle: String,
    pub category: String,
    pub city: String,
    pub capacity_total: i64,
    pub quantity: i64,
    pub description: String,
    pub image_url: String,
    pub source_link: String,
    pub location_label: String,
    pub price_label: Option<String>,
    pub policies_enabled: bool,
    pub policy_count: i64,
    pub visibility: String,
    pub status: String,
    pub owner_user_id: Option<String>,
    pub owner_name: Option<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub requests: Vec<shared::AssetMemberRequest>,
    pub metrics: AssetRequestMetrics,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub menu_actions: Vec<String>,
    pub owner_released_at_iso: String,
    pub owner_avatar_url: Option<String>,
    pub moderation_status: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetExploreQuery {
    pub r#type: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub start_at_iso: String,
    #[serde(default)]
    pub end_at_iso: String,
    #[serde(default)]
    pub cursor: String,
    #[serde(default)]
    pub order: String,
    #[serde(default, deserialize_with = "optional_page_number")]
    pub page: Option<i32>,
    #[serde(default, deserialize_with = "optional_page_number")]
    pub page_size: Option<i32>,
}

fn optional_page_number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<i32>, D::Error> {
    let s = String::deserialize(d)?;
    if s.is_empty() {
        return Ok(None);
    }
    s.trim().parse().map(Some).map_err(serde::de::Error::custom)
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetExplorePage {
    pub items: Vec<Asset>,
    pub total: i64,
    pub next_cursor: Option<String>,
    pub checkout_result_states: std::collections::HashMap<String, String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AssetAvailabilityQuery {
    pub date_iso: String,
    pub range_start: String,
    pub range_end: String,
    pub filter: String,
    pub order: String,
    pub cursor: String,
    #[serde(deserialize_with = "optional_page_number")]
    pub page: Option<i32>,
    #[serde(deserialize_with = "optional_page_number")]
    pub page_size: Option<i32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetOccupancyStat {
    pub id: String,
    pub asset_id: String,
    pub owner_user_id: String,
    pub date_iso: String,
    pub start_at_iso: String,
    pub end_at_iso: String,
    pub occupied: i64,
    pub capacity: i64,
    pub pending_count: i64,
    pub pending_quantity: i64,
    pub item_count: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetOccupancyRow {
    pub id: String,
    pub asset_id: String,
    pub owner_user_id: String,
    pub user_id: String,
    pub date_iso: String,
    pub start_at_iso: Option<String>,
    pub end_at_iso: Option<String>,
    pub title: String,
    pub subtitle: Option<String>,
    pub detail: Option<String>,
    pub schedule_label: Option<String>,
    pub avatar_initials: Option<String>,
    pub avatar_url: Option<String>,
    pub gender: String,
    pub status: String,
    pub request_kind: String,
    pub quantity: i64,
    pub occupied: i64,
    pub capacity: i64,
    pub remaining: i64,
    pub pending_count: i64,
    pub pending_quantity: i64,
    pub event_id: Option<String>,
    pub event_title: Option<String>,
    pub sub_event_id: Option<String>,
    pub sub_event_title: Option<String>,
    pub sub_event_start_at_iso: Option<String>,
    pub sub_event_end_at_iso: Option<String>,
    pub menu_actions: Vec<String>,
    pub workspace_group_id: Option<String>,
    pub workspace_group_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetOccupancyPage<T> {
    pub items: Vec<T>,
    pub total: usize,
    pub next_cursor: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AssetMakeManagerRequest {
    pub user_id: Option<String>,
    pub asset_id: Option<String>,
    pub target_user_id: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AssetDeleteRequest {
    pub user_id: Option<String>,
    pub asset_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetWrite {
    pub id: Option<String>,
    pub r#type: Option<String>,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub category: Option<String>,
    pub city: Option<String>,
    pub capacity_total: Option<i32>,
    pub quantity: Option<i32>,
    pub description: Option<String>,
    pub details: Option<String>,
    pub image_url: Option<String>,
    pub source_link: Option<String>,
    pub routes: Option<Vec<Option<String>>>,
    pub policies_enabled: Option<bool>,
    pub policies: Option<Vec<Option<shared::PolicyItem>>>,
    pub pricing: Option<shared::PricingConfig>,
    pub visibility: Option<String>,
    pub requests: Option<Vec<Option<shared::AssetMemberRequest>>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetReplaceRequest {
    pub user_id: Option<String>,
    pub assets: Option<Vec<Option<AssetWrite>>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetUpsertRequest {
    pub user_id: Option<String>,
    pub asset: Option<AssetWrite>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetRequestsSaveRequest {
    pub user_id: Option<String>,
    pub asset_id: Option<String>,
    pub requests: Option<Vec<Option<shared::AssetMemberRequest>>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetMemberStatusChangeRequest {
    pub asset_id: Option<String>,
    pub event_id: Option<String>,
    pub sub_event_id: Option<String>,
    pub actor_user_id: Option<String>,
    pub action: Option<String>,
    pub request: Option<shared::AssetMemberRequest>,
    pub payment_session_id: Option<String>,
    pub previous_manager_user_id: Option<String>,
    pub accepted_policy_ids: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetMemberStatusChange {
    pub asset_id: String,
    pub event_id: String,
    pub sub_event_id: String,
    pub user_id: String,
    pub previous_status: Option<String>,
    pub status: String,
    pub accepted_member_delta: i32,
    pub pending_member_delta: i32,
    pub resource_assignment_removed: bool,
    pub payment_totals: Option<serde_json::Value>,
}
