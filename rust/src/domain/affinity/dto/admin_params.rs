use serde::Deserialize;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AdminParamField {
    pub key: Option<String>,
    pub number_value: Option<f64>,
    pub text_value: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AdminParamsRequest {
    pub admin_user_id: Option<String>,
    pub section_key: Option<String>,
    pub fields: Option<Vec<Option<AdminParamField>>>,
    pub summary: Option<String>,
    pub version: Option<i32>,
}
