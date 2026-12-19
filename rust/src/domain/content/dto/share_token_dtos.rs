#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareTokenCreateRequest {
    pub kind: Option<String>,
    pub entity_id: Option<String>,
    pub asset_type: Option<String>,
    pub owner_user_id: Option<String>,
}
