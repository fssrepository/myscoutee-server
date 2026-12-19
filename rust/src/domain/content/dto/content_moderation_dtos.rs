use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub enabled: Option<bool>,
    pub auto_approve: bool,
    pub delay_minutes: i32,
    pub categories: Option<Vec<String>>,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct SaveSettings {
    pub admin_user_id: String,
    pub expected_revision: i64,
    pub settings: Option<Settings>,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Decision {
    pub admin_user_id: String,
    pub command_id: String,
    pub expected_version: i64,
    pub status: String,
    pub message: Option<String>,
}
#[derive(Default)]
pub struct Reviewer {
    pub id: String,
    pub name: String,
    pub initials: String,
}
