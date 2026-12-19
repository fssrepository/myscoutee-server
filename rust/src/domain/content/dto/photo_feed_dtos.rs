use myscoutee_base::domain::media::dto::{ImageDetailsDto, ImageEventReference};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedCreate {
    pub id: String,
    pub image_urls: Vec<String>,
    pub image_details: Option<BTreeMap<String, ImageDetailsDto>>,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct FeedSync {
    pub page_size: i32,
    pub cursor: Option<String>,
    pub status: String,
    pub seen_post_ids: Vec<String>,
    pub post_ids: Vec<String>,
}
pub struct FeedCursor {
    pub bucket: i32,
    pub created_at_iso: String,
    pub id: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedEventOption {
    pub event: ImageEventReference,
    pub image_url: String,
    pub start_at_iso: String,
}
