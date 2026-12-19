use serde::Deserialize;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ServiceRequest {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub service_context: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub event_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub sub_event_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub asset_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub target_user_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub title: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub last_message: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub campaign_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub case_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub announcement_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub case_offer_id: String,
}
