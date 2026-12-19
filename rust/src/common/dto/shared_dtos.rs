use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PricingAction {
    pub kind: Option<String>,
    pub value: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PricingSlotOverride {
    pub id: Option<String>,
    pub slot_id: Option<String>,
    pub label: Option<String>,
    pub start_at: Option<String>,
    pub end_at: Option<String>,
    pub price: Option<f64>,
    pub currency: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PricingQuantityRule {
    pub id: Option<String>,
    pub min_quantity: Option<i32>,
    pub action: Option<PricingAction>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PricingDemandRule {
    pub id: Option<String>,
    pub operator: Option<String>,
    pub capacity_filled_percent: Option<i32>,
    pub action: Option<PricingAction>,
    pub applies_to: Option<String>,
    pub slot_ids: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PricingTimeRule {
    pub id: Option<String>,
    pub trigger: Option<String>,
    pub offset_value: Option<i32>,
    pub specific_date_start: Option<String>,
    pub specific_date_end: Option<String>,
    pub action: Option<PricingAction>,
    pub applies_to: Option<String>,
    pub slot_ids: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PricingCancellationRule {
    pub id: Option<String>,
    pub offset_unit: Option<String>,
    pub offset_value: Option<i32>,
    pub refund_kind: Option<String>,
    pub refund_value: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PricingCancellationPolicy {
    pub enabled: Option<bool>,
    pub rules: Option<Vec<PricingCancellationRule>>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PricingPromoCode {
    pub id: Option<String>,
    pub code: Option<String>,
    pub action: Option<PricingAction>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PricingAudienceSettings {
    pub enabled: Option<bool>,
    pub member_price: Option<f64>,
    pub vip_price: Option<f64>,
    pub invite_only_discount_percent: Option<i32>,
    pub promo_codes: Option<Vec<PricingPromoCode>>,
    pub sold_out_label: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PricingConfig {
    pub mode: Option<String>,
    pub base_price: Option<f64>,
    pub currency: Option<String>,
    pub tax_mode: Option<String>,
    pub charge_type: Option<String>,
    pub quantity_rules_enabled: Option<bool>,
    pub quantity_rules: Option<Vec<PricingQuantityRule>>,
    pub min_price: Option<f64>,
    pub max_price: Option<f64>,
    pub rounding: Option<String>,
    pub demand_rules_enabled: Option<bool>,
    pub demand_rules: Option<Vec<PricingDemandRule>>,
    pub time_rules_enabled: Option<bool>,
    pub time_rules: Option<Vec<PricingTimeRule>>,
    pub cancellation_policy: Option<PricingCancellationPolicy>,
    pub slot_pricing_enabled: Option<bool>,
    pub slot_overrides: Option<Vec<PricingSlotOverride>>,
    pub audience: Option<PricingAudienceSettings>,
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubEventGroupItem {
    pub id: Option<String>,
    pub name: Option<String>,
    pub capacity_min: Option<i32>,
    pub capacity_max: Option<i32>,
    pub source: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubEventItem {
    pub id: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub start_at: Option<String>,
    pub end_at: Option<String>,
    pub location: Option<String>,
    pub created_by_user_id: Option<String>,
    pub tournament_group_capacity_min: Option<i32>,
    pub tournament_group_capacity_max: Option<i32>,
    pub tournament_leaderboard_type: Option<String>,
    pub tournament_advance_per_group: Option<i32>,
    pub optional: Option<bool>,
    pub pricing: Option<PricingConfig>,
    pub capacity_min: Option<i32>,
    pub capacity_max: Option<i32>,
    pub members_accepted: Option<i32>,
    pub members_pending: Option<i32>,
    pub cars_pending: Option<i32>,
    pub accommodation_pending: Option<i32>,
    pub supplies_pending: Option<i32>,
    pub cars_accepted: Option<i32>,
    pub accommodation_accepted: Option<i32>,
    pub supplies_accepted: Option<i32>,
    pub cars_capacity_min: Option<i32>,
    pub cars_capacity_max: Option<i32>,
    pub accommodation_capacity_min: Option<i32>,
    pub accommodation_capacity_max: Option<i32>,
    pub supplies_capacity_min: Option<i32>,
    pub supplies_capacity_max: Option<i32>,
    pub slot_start_offset_minutes: Option<i32>,
    pub slot_duration_minutes: Option<i32>,
    pub groups_count: Option<i32>,
    pub groups_pending: Option<i32>,
    pub stage_status: Option<String>,
    pub stage_status_reason: Option<String>,
    pub stage_status_updated_at: Option<String>,
    pub stage_finalized_at: Option<String>,
    pub stage_finalized_by_user_id: Option<String>,
    pub stage_result_revision: Option<i32>,
    pub groups: Option<Vec<SubEventGroupItem>>,
    pub runtime_kind: Option<String>,
    pub event_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PolicyItem {
    pub id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub required: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubEventDefinition {
    pub id: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub timing: Option<String>,
    pub offset_minutes: Option<i32>,
    pub duration_minutes: Option<i32>,
    pub location: Option<String>,
    pub tournament_group_capacity_min: Option<i32>,
    pub tournament_group_capacity_max: Option<i32>,
    pub tournament_leaderboard_type: Option<String>,
    pub tournament_advance_per_group: Option<i32>,
    pub optional: Option<bool>,
    pub pricing: Option<PricingConfig>,
    pub capacity_min: Option<i32>,
    pub capacity_max: Option<i32>,
    pub icon: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EventSlotTemplate {
    pub id: Option<String>,
    pub start_at: Option<String>,
    pub override_date: Option<String>,
    pub closed: Option<bool>,
    pub sub_event_definitions: Option<Vec<SubEventDefinition>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationCoordinates {
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TournamentCurrentStage {
    pub id: Option<String>,
    pub name: Option<String>,
    pub stage_number: Option<i32>,
    pub total_stages: Option<i32>,
    pub status: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MingleConfiguration {
    pub group_size: Option<i32>,
    pub planned_rounds: Option<i32>,
    pub round_duration_minutes: Option<i32>,
    pub break_duration_minutes: Option<i32>,
    pub require_gender_balance: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSlotOccurrence {
    pub id: Option<String>,
    pub parent_event_id: Option<String>,
    pub slot_template_id: Option<String>,
    pub title: Option<String>,
    pub timeframe: Option<String>,
    pub start_at_iso: Option<String>,
    pub end_at_iso: Option<String>,
    pub capacity_total: Option<i32>,
    pub accepted_members: Option<i32>,
    pub pending_members: Option<i32>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ActivitySubEventResourceReadRequest {
    pub owner_id: String,
    pub sub_event_id: String,
    pub resource_type: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivitySubEventResourceReadReceipt {
    pub owner_id: String,
    pub sub_event_id: String,
    pub group_id: String,
    pub resource_type: String,
    pub user_id: String,
    pub read_at_iso: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubEventSupplyContributionEntry {
    pub id: String,
    pub user_id: String,
    pub quantity: i64,
    pub added_at_iso: String,
    pub name: Option<String>,
    pub initials: Option<String>,
    pub gender: Option<String>,
    pub age: Option<i64>,
    pub city: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubEventSupplyContributionPage {
    pub items: Vec<SubEventSupplyContributionEntry>,
    pub total: usize,
    pub page: i32,
    pub page_size: i32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
#[derive(PartialEq)]
pub struct AssetRequestBooking {
    pub event_id: Option<String>,
    pub event_title: Option<String>,
    pub sub_event_id: Option<String>,
    pub sub_event_title: Option<String>,
    pub slot_key: Option<String>,
    pub slot_label: Option<String>,
    pub timeframe: Option<String>,
    pub start_at_iso: Option<String>,
    pub end_at_iso: Option<String>,
    pub quantity: Option<i64>,
    pub total_amount: Option<f64>,
    pub previous_total_amount: Option<f64>,
    pub currency: Option<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub accepted_policy_ids: Vec<String>,
    pub payment_session_id: Option<String>,
    pub inventory_applied: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AssetMemberRequest {
    pub id: Option<String>,
    pub user_id: Option<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub name: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub initials: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub gender: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub status: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub note: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub request_kind: String,
    pub requested_at_iso: Option<String>,
    pub booking: Option<AssetRequestBooking>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub menu_actions: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubEventResourceMetric {
    pub accepted: i64,
    pub pending: i64,
    pub capacity_min: i64,
    pub capacity_max: i64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubEventAssignedAssetSettings {
    pub capacity_min: Option<i64>,
    pub capacity_max: Option<i64>,
    pub quantity: Option<i64>,
    pub added_by_user_id: Option<String>,
    pub route_enabled: Option<bool>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub routes: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ActivitySubEventAssetRemovalRequest {
    pub owner_id: String,
    pub sub_event_id: String,
    pub asset_owner_user_id: String,
    pub asset_id: String,
    pub user_id: String,
}
