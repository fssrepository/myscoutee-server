use mongodb::bson::{Bson, Document};
use myscoutee_base::domain::accounts::{profile_status, profile_strings};

pub fn activity_rate_visible(u: &Document) -> bool {
    let field = |k: &str| u.get_str(k).unwrap_or_default().trim();
    if field("userId").is_empty()
        || u.get_bool("operator") == Ok(true)
        || matches!(
            profile_status(field("status"), field("profileStatus")),
            "blocked" | "inactive" | "deleted" | "onboarding"
        )
    {
        return false;
    }
    !field("name").is_empty()
        || ["age", "locationCoordinates"]
            .iter()
            .any(|key| !matches!(u.get(*key), None | Some(Bson::Null)))
        || !profile_strings(u, "images").is_empty()
}
