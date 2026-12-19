use crate::{common::dto::shared_dtos as shared, domain::assets::dto::assets_dtos::AssetDetail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ActivitySubEventResourceState {
    pub owner_id: String,
    pub sub_event_id: String,
    pub asset_owner_user_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub asset_assignment_ids: BTreeMap<String, Vec<String>>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub asset_settings_by_type:
        BTreeMap<String, BTreeMap<String, shared::SubEventAssignedAssetSettings>>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub supply_contribution_entries_by_asset_id:
        BTreeMap<String, Vec<shared::SubEventSupplyContributionEntry>>,
    #[serde(skip_deserializing)]
    pub fallback_asset_cards_by_type: BTreeMap<String, Vec<AssetDetail>>,
    #[serde(skip_deserializing)]
    pub resource_metrics_by_type: BTreeMap<String, shared::SubEventResourceMetric>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivitySubEventResourceScope {
    pub viewer_state: ActivitySubEventResourceState,
    pub visible_states: Vec<ActivitySubEventResourceState>,
}
