use mongodb::bson::Document;
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RateMenuItem {
    pub id: String,
    pub user_id: String,
    pub secondary_user_id: Option<String>,
    pub mode: String,
    pub direction: String,
    pub social_context: Option<String>,
    pub bridge_user_id: Option<String>,
    pub bridge_count: Option<i32>,
    pub score_given: f64,
    pub score_received: f64,
    pub event_name: String,
    pub happened_at: String,
    pub distance_meters_exact: Option<i32>,
    pub met: bool,
    pub rating_snapshot: Option<Document>,
    pub campaign_id: Option<String>,
    pub rating_domain: Option<String>,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RateCounters {
    pub regular: std::collections::BTreeMap<String, usize>,
    pub social: std::collections::BTreeMap<String, usize>,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityRatePageResponse {
    pub rate_counters: Option<RateCounters>,
    pub items: Vec<RateMenuItem>,
    pub total: usize,
    pub next_cursor: Option<String>,
    pub users: Vec<serde_json::Value>,
    pub game_counter: i32,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateQuery {
    #[serde(rename = "userId")]
    pub _user_id: String,
    pub mode: String,
    pub direction: String,
    pub sort: Option<String>,
    pub sort_direction: Option<String>,
    pub secondary_filter: Option<String>,
    pub social_badge_enabled: Option<bool>,
    pub cursor: Option<String>,
    pub limit: Option<i32>,
    pub range_start_iso: Option<String>,
    pub range_end_iso: Option<String>,
    pub campaign_id: Option<String>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserRateRecord {
    pub id: Option<String>,
    pub from_user_id: Option<String>,
    pub to_user_id: Option<String>,
    pub rate: Option<f64>,
    pub mode: Option<String>,
    pub created_at_iso: Option<String>,
    pub updated_at_iso: Option<String>,
    pub owner_user_id: Option<String>,
    pub display_id: Option<String>,
    pub display_direction: Option<String>,
    pub social_context: Option<String>,
    pub bridge_user_id: Option<String>,
    pub bridge_count: Option<i32>,
    pub score_given: Option<f64>,
    pub score_received: Option<f64>,
    pub event_name: Option<String>,
    pub happened_at_iso: Option<String>,
    pub distance_meters_exact: Option<i32>,
    pub rating_snapshot: Option<Document>,
    pub campaign_id: Option<String>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserRatesSyncRequest {
    pub rates: Option<Vec<Option<UserRateRecord>>>,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserRatesSyncResponse {
    pub synced_rate_ids: Vec<String>,
    pub failed_rate_ids: Vec<String>,
}
