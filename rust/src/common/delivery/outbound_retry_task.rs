use mongodb::bson::Document;
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobRun {
    pub rule_key: String,
    pub group_id: Option<String>,
    pub started_at_iso: Option<String>,
}
#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboundRetryTask {
    #[serde(rename = "_id")]
    pub id: String,
    pub request: Document,
    #[serde(default, deserialize_with = "myscoutee_base::common::null_default")]
    pub jobs: Vec<JobRun>,
    pub status: String,
    pub attempt_count: i32,
    pub next_attempt_at: Option<mongodb::bson::DateTime>,
    pub claim: Option<String>,
    pub last_error: Option<String>,
    pub report_attempts: Option<i32>,
    pub report_claim: Option<String>,
}
