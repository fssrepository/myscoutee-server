pub mod community_group_profiles;
pub mod home_game_cards;
mod home_game_filters;
mod home_game_stack;
pub mod home_user_profile;
mod impressions;
mod profile_menu_counters;
mod realtime_cursor;
pub mod realtime_snapshot;
pub mod user_activity_counters;
pub mod user_experience_profiles;
pub mod user_page_filter_preferences;
pub fn chat_counters(u: &mongodb::bson::Document) -> serde_json::Value {
    profile_menu_counters::activities(u)
}
pub mod account_inactivity;
pub mod account_support_case_counter;
pub mod contact_chat_access_workflow;
pub mod deleted_account_purge;
pub mod measurement_eligibility;
pub mod moderation_submission;
pub mod navigator_contacts;
pub mod organizer_following;
pub mod profile_moderation;

#[cfg(feature = "transport")]
mod owned_purge;
