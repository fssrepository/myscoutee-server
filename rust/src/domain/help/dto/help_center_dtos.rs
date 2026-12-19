use myscoutee_base::domain::help::HelpCenterSection;
use serde::Deserialize;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RevisionSave {
    pub actor_user_id: Option<String>,
    pub base_revision_id: Option<String>,
    pub context_key: Option<String>,
    pub lang: Option<String>,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub header_color: Option<String>,
    pub presentation: Option<String>,
    pub sections: Option<Vec<Option<HelpCenterSection>>>,
}
