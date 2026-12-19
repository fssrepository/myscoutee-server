use super::auth_dtos::UserGameFilterPreferences;
use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserGameCardsQueryRequest {
    pub mode: Option<String>,
    pub left_query: Option<String>,
    pub right_query: Option<String>,
    pub filter_preferences: Option<UserGameFilterPreferences>,
    pub cursor: Option<String>,
    pub page_size: Option<i32>,
    pub excluded_card_user_ids: Option<Vec<String>>,
    pub excluded_social_card_ids: Option<Vec<String>>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserGameSocialCard {
    pub id: String,
    pub user_id: String,
    pub secondary_user_id: Option<String>,
    pub social_context: Option<String>,
    pub bridge_user_id: Option<String>,
    pub bridge_count: Option<i32>,
    pub event_name: Option<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserGameCardsQueryResponse {
    pub filter_count: usize,
    pub card_user_ids: Vec<String>,
    pub next_cursor: Option<String>,
    pub users: Vec<serde_json::Value>,
    pub social_cards: Vec<UserGameSocialCard>,
}
