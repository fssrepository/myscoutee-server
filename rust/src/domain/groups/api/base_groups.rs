pub const BASE_IDS: &[&str] = &["myscoutee-work", "myscoutee-community"];

pub fn base_id(kind: &str) -> Option<&'static str> {
    match kind {
        "work" => Some(BASE_IDS[0]),
        "community" => Some(BASE_IDS[1]),
        _ => None,
    }
}
