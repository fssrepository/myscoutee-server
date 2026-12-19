use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EventLeaderboardEntryUpsertRequest {
    pub actor_user_id: Option<String>,
    pub event_id: Option<String>,
    pub sub_event_id: Option<String>,
    pub group_id: Option<String>,
    pub mode: Option<String>,
    pub member_id: Option<String>,
    pub score_value: Option<i32>,
    pub note: Option<String>,
    pub home_member_id: Option<String>,
    pub away_member_id: Option<String>,
    pub home_score: Option<i32>,
    pub away_score: Option<i32>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventTournamentGroup {
    pub id: String,
    pub name: String,
    pub source: String,
    pub capacity_min: i32,
    pub capacity_max: i32,
    pub members_accepted: i32,
    pub members_pending: i32,
    pub member_owner_type: String,
    pub member_owner_id: String,
    pub viewer_accepted: bool,
    pub resource_metrics_by_type: std::collections::BTreeMap<String, EventTournamentResourceMetric>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventTournamentResourceMetric {
    pub accepted: i32,
    pub pending: i32,
    pub capacity_min: i32,
    pub capacity_max: i32,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventTournamentStage {
    pub sub_event_id: String,
    pub title: String,
    pub description: String,
    pub location: String,
    pub start_at: String,
    pub end_at: String,
    pub stage_number: i32,
    pub stage_status: String,
    pub leaderboard_type: String,
    pub advance_per_group: i32,
    pub groups: Vec<EventTournamentGroup>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventTournamentGroupsState {
    pub event_id: String,
    pub title: String,
    pub subtitle: String,
    pub can_manage: bool,
    pub stages: Vec<EventTournamentStage>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EventTournamentGroupUpsertRequest {
    pub actor_user_id: Option<String>,
    pub event_id: Option<String>,
    pub slot_id: Option<String>,
    pub sub_event_id: Option<String>,
    pub group_id: Option<String>,
    pub name: Option<String>,
    pub capacity_min: Option<i32>,
    pub capacity_max: Option<i32>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EventTournamentGroupDeleteRequest {
    pub actor_user_id: Option<String>,
    pub event_id: Option<String>,
    pub slot_id: Option<String>,
    pub sub_event_id: Option<String>,
    pub group_id: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventLeaderboardMember {
    pub member_id: String,
    pub member_name: String,
    pub initials: String,
    pub avatar_url: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventLeaderboardScoreEntry {
    pub id: String,
    pub member_id: String,
    pub value: i32,
    pub note: String,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventLeaderboardFifaMatch {
    pub id: String,
    pub home_member_id: String,
    pub away_member_id: String,
    pub home_score: i32,
    pub away_score: i32,
    pub note: String,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventLeaderboardScoreStandingRow {
    pub member_id: String,
    pub member_name: String,
    pub total: i32,
    pub updates: i32,
    pub position_label: String,
    pub participant_state: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventLeaderboardFifaStandingRow {
    pub member_id: String,
    pub member_name: String,
    pub points: i32,
    pub played: i32,
    pub wins: i32,
    pub draws: i32,
    pub losses: i32,
    pub goals_for: i32,
    pub goals_against: i32,
    pub goal_diff: i32,
    pub position_label: String,
    pub participant_state: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventLeaderboardGroup {
    pub group_id: String,
    pub title: String,
    pub member_count: i32,
    pub advance_per_group: i32,
    pub advancing_member_ids: Vec<String>,
    pub members: Vec<EventLeaderboardMember>,
    pub score_entries: Vec<EventLeaderboardScoreEntry>,
    pub fifa_matches: Vec<EventLeaderboardFifaMatch>,
    pub score_rows: Vec<EventLeaderboardScoreStandingRow>,
    pub fifa_rows: Vec<EventLeaderboardFifaStandingRow>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventLeaderboardState {
    pub event_id: String,
    pub sub_event_id: String,
    pub title: String,
    pub leaderboard_type: String,
    pub groups: Vec<EventLeaderboardGroup>,
}
