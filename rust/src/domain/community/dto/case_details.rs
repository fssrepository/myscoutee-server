use crate::common::dto::shared_dtos::PolicyItem;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardTask {
    pub id: String,
    pub title: String,
    pub description: String,
    pub status: String,
    pub assignee_account_ids: Vec<String>,
    pub depends_on_ids: Vec<String>,
    pub start_at_iso: Option<String>,
    pub end_at_iso: Option<String>,
    pub offer_ids: Option<Vec<String>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    pub action: String,
    pub version: Option<i64>,
    pub member_account_ids: Option<Vec<String>>,
    pub provider_account_id: Option<String>,
    pub service_id: Option<String>,
    pub offer_id: Option<String>,
    pub task_id: Option<String>,
    pub amount: Option<f64>,
    pub currency: Option<String>,
    pub note: Option<String>,
    pub work_policy: Option<String>,
    pub refund_policy: Option<String>,
    pub work_policies: Option<Vec<PolicyItem>>,
    pub refund_policies: Option<Vec<PolicyItem>>,
    pub task: Option<BoardTask>,
}
