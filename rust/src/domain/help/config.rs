use crate::domain::groups::api::base_groups::BASE_IDS;
use myscoutee_base::domain::help;

pub fn documents() -> help::Config {
    help::Config {
        languages: &[
            ("en", "English"),
            ("hu", "Magyar"),
            ("de", "Deutsch"),
            ("es", "Español"),
        ],
        groups: BASE_IDS,
        landing: &[
            "landing.home",
            "landing.guide",
            "landing.consent",
            "landing.setup",
            "landing.demo",
            "landing.auth",
            "landing.registration",
        ],
    }
}
