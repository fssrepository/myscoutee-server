use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EventExploreFilters {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub friends_only: bool,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub open_spots_only: bool,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub topic: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub mode: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub followed_only: bool,
}

#[derive(Deserialize)]
pub struct UserPageFilterPreferences {
    pub filters: EventExploreFilters,
}
