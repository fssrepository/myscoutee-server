use crate::common::dto::shared_dtos as shared;
use myscoutee_base::domain::media::dto::media_dtos::ImageDetailsDto;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PricingSummaryRow {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub key: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub label: String,
    pub detail: Option<String>,
    pub amount: Option<f64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub currency: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub multiplier: i32,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutSlot {
    pub id: String,
    pub parent_event_id: String,
    pub slot_source_id: String,
    pub slot_template_id: String,
    pub title: Option<String>,
    pub timeframe: String,
    pub start_at_iso: String,
    pub end_at_iso: String,
    pub capacity_total: i32,
    pub accepted_members: i32,
    pub pending_members: i32,
    pub available_slots: i32,
    pub booked_by_viewer: bool,
    pub amount: f64,
    pub currency: String,
    pub pricing_summary_rows: Vec<PricingSummaryRow>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutSlotDay {
    pub date_key: String,
    pub slot_count: i32,
    pub available_slots: i32,
    pub booked_by_viewer: bool,
    pub lowest_amount: f64,
    pub currency: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CheckoutLineItem {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub kind: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub label: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub detail: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub amount: f64,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub currency: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CheckoutBasketItem {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub kind: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub slot_source_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub slot_template_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub selected_date_key: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub sub_event_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub resource_type: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub label: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub detail: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub amount: f64,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub currency: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub quantity: i32,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub status: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub result_state: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub pricing_summary_rows: Vec<PricingSummaryRow>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub checkout_session_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub created_at_iso: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub updated_at_iso: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub expires_at_iso: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutBasket {
    pub user_id: String,
    pub source_id: String,
    pub status: String,
    pub items: Vec<CheckoutBasketItem>,
    pub pricing_summary_rows: Vec<PricingSummaryRow>,
    pub line_items: Vec<CheckoutLineItem>,
    pub total_amount: f64,
    pub currency: String,
    pub slot_source_id: Option<String>,
    pub selected_date_key: Option<String>,
    pub checkout_session_id: Option<String>,
    pub expires_at_iso: Option<String>,
    pub applied_promo_codes: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutStateChange {
    pub source_id: Option<String>,
    pub checkout_state: Option<String>,
    pub result_state: Option<String>,
    pub checkout_session_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CheckoutAssetSelection {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub sub_event_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub resource_type: String,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CheckoutRequest {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub user_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub optional_sub_event_ids: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub asset_selections: Vec<CheckoutAssetSelection>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub accepted_policy_ids: Vec<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub pricing_summary_rows: Vec<PricingSummaryRow>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub line_items: Vec<CheckoutLineItem>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub total_amount: f64,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub pending_reason: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub payment_method_id: String,

    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub slot_source_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub checkout_state: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub currency: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub applied_promo_codes: Vec<Option<String>>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub basket_items: Vec<Option<CheckoutBasketItem>>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct CheckoutSlotsQuery {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub event_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub view: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub order: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub anchor_date: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub range_start: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub range_end: String,
    pub limit: Option<i32>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub cursor: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutOptionalSubEvent {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub start_at: Option<String>,
    pub end_at: Option<String>,
    pub capacity_total: i32,
    pub reserved_count: i32,
    pub available_count: i32,
    pub amount: f64,
    pub currency: String,
    pub pricing_summary_rows: Vec<PricingSummaryRow>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutSlotsResult {
    pub event_id: String,
    pub mode: Option<String>,
    pub days: Vec<CheckoutSlotDay>,
    pub slots: Vec<CheckoutSlot>,
    pub total: i32,
    pub next_cursor: Option<String>,
    pub currency: String,
    pub optional_sub_events: Vec<CheckoutOptionalSubEvent>,
    pub checkout_basket: Option<CheckoutBasket>,
}
#[derive(Default)]
pub struct CheckoutReservations {
    pub slots: std::collections::HashMap<String, i32>,
    pub optional: std::collections::HashMap<String, i32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutSession {
    pub id: String,
    pub provider: String,
    pub mode: String,
    pub status: String,
    pub amount: f64,
    pub currency: String,
    pub payment_url: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventDetail {
    pub sync_key: String,
    pub id: String,
    pub user_id: String,
    pub r#type: String,
    pub status: String,
    pub status_before_suppression: String,
    pub admin_ids: Vec<String>,
    pub avatar: String,
    pub title: String,
    pub subtitle: String,
    pub timeframe: String,
    pub inviter: Option<String>,
    pub unread: i64,
    pub activity: i64,
    pub trashed_at_iso: Option<String>,
    pub creator_user_id: String,
    pub creator_name: String,
    pub creator_initials: String,
    pub creator_gender: String,
    pub creator_city: String,
    pub visibility: String,
    pub blind_mode: String,
    pub start_at_iso: String,
    pub end_at_iso: String,
    pub distance_km: Option<f64>,
    pub image_url: String,
    pub source_link: String,
    pub location: String,
    pub location_coordinates: Option<shared::LocationCoordinates>,
    pub capacity_min: Option<i64>,
    pub capacity_max: Option<i64>,
    pub capacity_total: i64,
    pub capacity_total_actual: i64,
    pub full: bool,
    pub auto_inviter: bool,
    pub frequency: String,
    pub ticketing: bool,
    pub approval_required: bool,
    pub pricing: Option<shared::PricingConfig>,
    pub policies_enabled: bool,
    pub policies: Vec<shared::PolicyItem>,
    pub slots_enabled: bool,
    pub slot_templates: Vec<shared::EventSlotTemplate>,
    pub parent_event_id: String,
    pub slot_template_id: String,
    pub generated: bool,
    pub event_type: String,
    pub next_slot: Option<shared::EventSlotOccurrence>,
    pub upcoming_slots: Vec<shared::EventSlotOccurrence>,
    pub accepted_members: i64,
    pub pending_members: i64,
    pub accepted_member_user_ids: Vec<String>,
    pub pending_member_user_ids: Vec<String>,
    pub invited_member_user_ids: Vec<String>,
    pub pending_request_member_user_ids: Vec<String>,
    pub pending_reason: Option<String>,
    pub topics: Vec<String>,
    pub sub_events_enabled: bool,
    pub sub_event_definitions: Vec<shared::SubEventDefinition>,
    pub sub_events: Vec<shared::SubEventItem>,
    pub mode: String,
    pub mingle_configuration: Option<shared::MingleConfiguration>,
    pub current_stage: Option<shared::TournamentCurrentStage>,
    pub rating: f64,
    pub boost: f64,
    pub affinity: f64,
    pub payment_session_id: Option<String>,
    pub image_urls: Vec<String>,
    pub image_details: Option<std::collections::BTreeMap<String, ImageDetailsDto>>,
    pub payment_deadline_hours: i64,
    pub payment_deadline_enabled: bool,
    pub campaign_id: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EventSubEventsQuery {
    pub user_id: Option<String>,
    pub event_id: Option<String>,
    pub order: Option<String>,
    pub view: Option<String>,
    pub anchor_date: Option<String>,
    pub range_start: Option<String>,
    pub range_end: Option<String>,
    pub participant_only: Option<bool>,
    pub page: Option<i32>,
    pub page_size: Option<i32>,
    pub cursor: Option<String>,
    pub calendar_cell_limit: Option<i32>,
    pub calendar_time_zone: Option<String>,
}
#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSubEventsSlot {
    pub id: String,
    pub parent_event_id: String,
    pub slot_source_id: Option<String>,
    pub slot_template_id: Option<String>,
    pub title: Option<String>,
    pub timeframe: Option<String>,
    pub start_at: String,
    pub end_at: String,
    pub sub_event_items: Vec<shared::SubEventItem>,
    pub current_stage: Option<shared::TournamentCurrentStage>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSubEventsCalendarCell {
    pub start_at: String,
    pub end_at: String,
    pub count: usize,
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSubEventsResult {
    pub mode: String,
    pub slots: Vec<EventSubEventsSlot>,
    pub total: usize,
    pub next_cursor: Option<String>,
    pub can_access_resources: bool,
    pub calendar_cells: Vec<EventSubEventsCalendarCell>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EventStageActionRequest {
    pub user_id: Option<String>,
    pub source_id: Option<String>,
    pub slot_source_id: Option<String>,
    pub sub_event_id: Option<String>,
    pub sub_event_index: Option<i32>,
    pub action: Option<String>,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsFilterRequest {
    pub user_id: Option<String>,
    pub filter: Option<String>,
    pub hosting_publication_filter: Option<String>,
    pub secondary_filter: Option<String>,
    pub sort: Option<String>,
    pub view: Option<String>,
    pub limit: Option<i32>,
    pub cursor: Option<String>,
    pub anchor_date: Option<String>,
    pub range_start: Option<String>,
    pub range_end: Option<String>,
    pub campaign_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventsExploreQuery {
    pub user_id: Option<String>,
    pub order: Option<String>,
    pub view: Option<String>,
    pub friends_only: Option<bool>,
    pub open_spots_only: Option<bool>,
    pub topic: Option<String>,
    pub limit: Option<i32>,
    pub cursor: Option<String>,
    pub excluded_source_ids: Option<Vec<String>>,
    pub mode: Option<String>,
    pub followed_only: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: Option<String>,
    pub user_id: Option<String>,
    pub status: String,
    pub admin_ids: Vec<String>,
    pub title: String,
    pub subtitle: String,
    pub timeframe: String,
    pub inviter: Option<String>,
    pub activity: i64,
    pub creator_user_id: Option<String>,
    pub creator_name: String,
    pub creator_initials: String,
    pub creator_avatar_url: String,
    pub creator_city: String,
    pub organizer_user_id: Option<String>,
    pub visibility: String,
    pub start_at_iso: Option<String>,
    pub end_at_iso: Option<String>,
    pub distance_km: f64,
    pub image_url: String,
    pub location: String,
    pub capacity_min: Option<i64>,
    pub capacity_max: Option<i64>,
    pub capacity_total: i64,
    pub full: bool,
    pub event_type: String,
    pub mode: String,
    pub current_stage: Option<shared::TournamentCurrentStage>,
    pub ticketing: bool,
    pub pricing: Option<shared::PricingConfig>,
    pub policies_enabled: bool,
    pub policies: Vec<shared::PolicyItem>,
    pub slots_enabled: bool,
    pub slot_templates: Vec<shared::EventSlotTemplate>,
    pub next_slot: Option<shared::EventSlotOccurrence>,
    pub upcoming_slots: Vec<shared::EventSlotOccurrence>,
    pub sub_events_enabled: bool,
    pub sub_event_definitions: Vec<shared::SubEventDefinition>,
    pub sub_events: Vec<shared::SubEventItem>,
    pub accepted_members: i64,
    pub pending_members: i64,
    pub accepted_member_user_ids: Vec<String>,
    pub pending_member_user_ids: Vec<String>,
    pub invited_member_user_ids: Vec<String>,
    pub pending_request_member_user_ids: Vec<String>,
    pub pending_reason: Option<String>,
    pub current_user_membership_status: String,
    pub approval_required: bool,
    pub checkout_result_state: Option<String>,
    pub boost: f64,
    pub watched: bool,
    pub source_link: String,
    pub moderation_status: Option<String>,
    pub payment_deadline_hours: i64,
    pub payment_deadline_enabled: bool,
    pub cancelled: bool,
    pub cancellation_refunds_pending: bool,
    pub can_cancel_for_full_refund: bool,
    pub campaign_id: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSyncRequest {
    pub sync_key: Option<String>,
    pub id: Option<String>,
    pub user_id: Option<String>,
    pub status: Option<String>,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub timeframe: Option<String>,
    pub activity: Option<i32>,
    pub creator_user_id: Option<String>,
    pub creator_name: Option<String>,
    pub creator_initials: Option<String>,
    pub creator_gender: Option<String>,
    pub creator_city: Option<String>,
    pub visibility: Option<String>,
    pub blind_mode: Option<String>,
    pub start_at_iso: Option<String>,
    pub end_at_iso: Option<String>,
    pub image_url: Option<String>,
    pub source_link: Option<String>,
    pub location: Option<String>,
    pub location_coordinates: Option<shared::LocationCoordinates>,
    pub capacity_min: Option<i32>,
    pub capacity_max: Option<i32>,
    pub capacity_total: Option<i32>,
    pub auto_inviter: Option<bool>,
    pub frequency: Option<String>,
    pub ticketing: Option<bool>,
    pub approval_required: Option<bool>,
    pub pricing: Option<shared::PricingConfig>,
    pub policies_enabled: Option<bool>,
    pub policies: Option<Vec<shared::PolicyItem>>,
    pub slots_enabled: Option<bool>,
    pub slot_templates: Option<Vec<shared::EventSlotTemplate>>,
    pub parent_event_id: Option<String>,
    pub slot_template_id: Option<String>,
    pub generated: Option<bool>,
    pub event_type: Option<String>,
    pub next_slot: Option<shared::EventSlotOccurrence>,
    pub topics: Option<Vec<String>>,
    pub sub_events_enabled: Option<bool>,
    pub sub_event_definitions: Option<Vec<shared::SubEventDefinition>>,
    pub mode: Option<String>,
    pub mingle_configuration: Option<shared::MingleConfiguration>,
    pub payment_session_id: Option<String>,
    pub image_urls: Option<Vec<String>>,
    pub image_details: Option<std::collections::BTreeMap<String, ImageDetailsDto>>,
    pub payment_deadline_hours: Option<i32>,
    pub payment_deadline_enabled: Option<bool>,
    pub campaign_id: Option<String>,
}
