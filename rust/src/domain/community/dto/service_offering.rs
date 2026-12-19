use crate::common::dto::shared_dtos::{EventSlotTemplate, PricingConfig};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ServiceOffering {
    #[serde(alias = "_id")]
    pub id: Option<String>,
    pub base_group_id: String,
    pub owner_account_id: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub category: String,
    pub image_urls: Option<Vec<String>>,
    pub max_distance_km: Option<f64>,
    pub languages: Option<Vec<String>>,
    pub staff_account_ids: Option<Vec<String>>,
    pub slots_enabled: bool,
    pub start_at_iso: Option<String>,
    pub end_at_iso: Option<String>,
    pub frequency: String,
    pub duration_minutes: i32,
    pub slot_templates: Option<Vec<EventSlotTemplate>>,
    pub pricing: Option<PricingConfig>,
    pub status: String,
    pub created_at_iso: String,
    pub updated_at_iso: String,
    pub version: Option<i64>,
    pub source_link: Option<String>,
}
