use myscoutee_base::domain::media::ImageDetailsDto;
use std::collections::BTreeMap;
#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IdeaPostSave {
    pub actor_user_id: Option<String>,
    pub id: Option<String>,
    pub content_key: Option<String>,
    pub lang: Option<String>,
    pub title: Option<String>,
    pub excerpt: Option<String>,
    pub content_html: Option<String>,
    pub image_url: Option<String>,
    pub image_urls: Option<Vec<Option<String>>>,
    pub removed_image_urls: Option<Vec<Option<String>>>,
    pub featured: Option<bool>,
    pub published: Option<bool>,
    pub submitted_at_iso: Option<String>,
    pub image_details: Option<BTreeMap<String, ImageDetailsDto>>,
}
