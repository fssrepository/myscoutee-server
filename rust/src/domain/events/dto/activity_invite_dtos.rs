use serde::Deserialize;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InviteCandidatesRequest {
    pub owner_id: Option<String>,
    pub owner_type: Option<String>,
    pub parent_owner_id: Option<String>,
    pub parent_owner_type: Option<String>,
    pub sort: Option<String>,
    pub page: Option<i32>,
    pub page_size: Option<i32>,
    pub existing_member_user_ids: Option<Vec<String>>,
    pub pending_invite_user_ids: Option<Vec<String>>,
    pub purpose: Option<String>,
}
