use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

pub fn normalize_topic(v: &str) -> String {
    v.trim()
        .trim_start_matches('#')
        .trim()
        .to_lowercase()
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect()
}
