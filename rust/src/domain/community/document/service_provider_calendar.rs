use crate::domain::events::dto::events_dtos::PricingSummaryRow;
use serde::{Deserialize, Serialize};
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Appointment {
    #[serde(alias = "_id")]
    pub id: String,
    pub case_id: String,
    pub service_id: String,
    pub provider_account_id: String,
    pub customer_account_id: String,
    pub slot_id: String,
    pub slot_template_id: String,
    pub start_at_iso: String,
    pub end_at_iso: String,
    pub status: String,
    pub amount: f64,
    pub currency: String,
    pub pricing_summary_rows: Vec<PricingSummaryRow>,
    pub created_at_iso: String,
    pub updated_at_iso: String,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Calendar {
    pub appointments: Vec<Appointment>,
    pub last_operation_id: Option<String>,
    pub last_operation_signature: Option<String>,
    pub version: Option<i64>,
}
