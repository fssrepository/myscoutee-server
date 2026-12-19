use serde::{Deserialize, Serialize};
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserFilterPreferencesRequest {
    pub filter_preferences: Option<UserGameFilterPreferences>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UserGameFilterPreferences {
    pub age_min: Option<i32>,
    pub age_max: Option<i32>,
    pub height_min_cm: Option<i32>,
    pub height_max_cm: Option<i32>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub interests: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub values: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub physiques: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub languages: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub genders: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub horoscopes: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub trait_labels: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub smoking: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub drinking: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub workout: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub pets: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub family_plans: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub children: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub love_styles: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub communication_styles: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub sexual_orientations: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub religions: Vec<String>,
}

impl UserGameFilterPreferences {
    pub fn normalize(&mut self) {
        for values in [
            &mut self.interests,
            &mut self.values,
            &mut self.physiques,
            &mut self.languages,
            &mut self.genders,
            &mut self.horoscopes,
            &mut self.trait_labels,
            &mut self.smoking,
            &mut self.drinking,
            &mut self.workout,
            &mut self.pets,
            &mut self.family_plans,
            &mut self.children,
            &mut self.love_styles,
            &mut self.communication_styles,
            &mut self.sexual_orientations,
            &mut self.religions,
        ] {
            *values = values
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct UserFeedbackSubmitRequest {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub user_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub category: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub subject: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub details: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct UserReportUserSubmitRequest {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub user_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub handle: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub reason: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub details: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub target_user_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub member_entry_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub event_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub event_title: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub event_start_at_iso: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source_type: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source_text: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub chat_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub message_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub asset_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub asset_type: String,
}
