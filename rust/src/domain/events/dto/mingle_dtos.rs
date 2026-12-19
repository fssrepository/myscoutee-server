use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MingleActionRequest {
    pub event_id: Option<String>,
    pub action: Option<String>,
    pub expected_revision: Option<i32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MingleParticipant {
    pub user_id: String,
    pub name: String,
    pub initials: String,
    pub avatar_url: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MingleTable {
    pub table_number: i32,
    pub sub_event_id: String,
    pub member_owner_id: String,
    pub participants: Vec<MingleParticipant>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MingleState {
    pub event_id: String,
    pub event_title: String,
    pub status: String,
    pub round_number: i32,
    pub planned_rounds: i32,
    pub phase_started_at_iso: Option<String>,
    pub phase_ends_at_iso: Option<String>,
    pub remaining_seconds: i64,
    pub table_number: Option<i32>,
    pub tables: Vec<MingleTable>,
    pub can_manage: bool,
    pub waiting_for_table: bool,
    pub revision: i32,
}
