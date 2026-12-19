use myscoutee_base::domain::media::api::{extract_key, storage_segment, valid_key};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DocumentAttachment {
    pub name: String,
    pub url: String,
    pub mime_type: String,
    pub size_bytes: i64,
}

impl DocumentAttachment {
    pub fn valid(&self, owners: &[&str], existing: &[Self]) -> bool {
        if self.name.trim().is_empty()
            || self.name.encode_utf16().count() > 250
            || !(1..=10485760).contains(&self.size_bytes)
        {
            return false;
        }
        if existing.contains(self) {
            return true;
        }
        if !self.url.starts_with("/api/media/private?key=") {
            return false;
        }
        let Some(key) = extract_key(&self.url.replace('&', "%26")) else {
            return false;
        };
        if !valid_key(&key) {
            return false;
        }
        let parts = key.split('/').collect::<Vec<_>>();
        parts.len() == 5
            && parts[0] == "private"
            && parts[1] == "documents"
            && owners.iter().any(|id| storage_segment(id) == parts[2])
    }
}
