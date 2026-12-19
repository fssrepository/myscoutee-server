use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MembersReplaceRequest {
    pub owner: MemberOwner,
    pub members: Option<Vec<mongodb::bson::Document>>,
    pub event_id: Option<String>,
    pub sub_event_id: Option<String>,
}

#[derive(Deserialize)]
pub struct MemberOwner {
    #[serde(rename = "ownerType")]
    pub kind: String,
    #[serde(rename = "ownerId")]
    pub id: String,
}
#[derive(Deserialize)]
pub struct KnownMember {
    pub id: String,
    pub revision: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MembersRequest {
    pub owner: MemberOwner,
    pub event_id: Option<String>,
    pub sub_event_id: Option<String>,
    pub asset_request_id: Option<String>,
    pub known_items: Option<Vec<KnownMember>>,
    pub user_ids: Option<Vec<String>>,
}
#[derive(Deserialize)]
pub struct SummariesRequest {
    pub owners: Vec<MemberOwner>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberActionRequest {
    pub owner: MemberOwner,
    pub target_user_id: String,
    pub action: String,
    pub event_id: Option<String>,
    pub sub_event_id: Option<String>,
    pub asset_request_id: Option<String>,
    pub target_member_id: Option<String>,
}
