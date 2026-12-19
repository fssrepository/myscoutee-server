use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NavigatorContact {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub user_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub name: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub initials: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub gender: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub city: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub avatar_url: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub headline: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub created_at_iso: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub updated_at_iso: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub methods: Vec<NavigatorContactMethod>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NavigatorContactMethod {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub r#type: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub value: String,
}
#[derive(Default, Deserialize)]
pub struct ContactChatAccessCommand {
    pub action: Option<String>,
    pub version: Option<i64>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactChatAccess {
    pub id: String,
    pub requested_by: String,
    pub status: String,
    pub requested_at_iso: String,
    pub decided_at_iso: Option<String>,
    pub version: Option<i64>,
    pub contact: NavigatorContact,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactChatAccessSnapshot {
    pub records: Vec<ContactChatAccess>,
    pub pending_count: i64,
    pub contacts: Vec<NavigatorContact>,
}
