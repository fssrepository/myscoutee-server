use crate::common::dto::shared_dtos::PolicyItem;
use serde::Deserialize;

#[derive(Deserialize)]
pub struct KnownGroup {
    pub id: String,
    pub revision: String,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub bucket: Option<String>,
    pub category: Option<String>,
    pub sort: Option<String>,
    pub limit: Option<i32>,
    pub known_items: Option<Vec<KnownGroup>>,
    pub tail_id: Option<String>,
    #[serde(skip)]
    pub cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Save {
    pub id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub image_url: Option<String>,
    pub category: String,
    pub visibility: String,
    #[serde(default)]
    pub hide_members: bool,
    pub policy: GroupPolicy,
    pub version: Option<i64>,
    pub group_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupPolicy {
    #[serde(default)]
    pub workspace: bool,
    #[serde(default)]
    pub enabled: bool,
    pub required_fields: Vec<String>,
    pub policies_enabled: Option<bool>,
    pub policies: Option<Vec<Option<PolicyItem>>>,
}
