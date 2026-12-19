use super::super::dto::auth_dtos::UserGameFilterPreferences;
use super::{
    home_user_profile::{rows, text},
    impressions::trait_filter_key,
};
use mongodb::bson::Document;
use myscoutee_base::domain::accounts::{count, profile_strings};
use std::collections::HashMap;

fn includes(values: &[String], value: &str) -> bool {
    if values.is_empty() {
        return true;
    }
    let key = value.trim().to_lowercase();
    values.iter().any(|v| v.trim().to_lowercase() == key)
}
fn intersects<'a>(values: &[String], mut fields: impl Iterator<Item = &'a str>) -> bool {
    values.is_empty() || fields.any(|v| !v.trim().is_empty() && includes(values, v))
}
pub(super) fn matches_game_filters(u: &Document, p: Option<&UserGameFilterPreferences>) -> bool {
    let Some(p) = p else { return true };
    let within = |n: i32, low: Option<i32>, high: Option<i32>| {
        low.is_none_or(|v| n >= v) && high.is_none_or(|v| n <= v)
    };
    if !within(count(u, "age") as i32, p.age_min, p.age_max) {
        return false;
    }
    let digits: String = text(u, "height")
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    if let Ok(height) = digits.parse::<i32>()
        && !within(height.clamp(40, 250), p.height_min_cm, p.height_max_cm)
    {
        return false;
    }
    if !includes(&p.physiques, text(u, "physique"))
        || !includes(&p.horoscopes, text(u, "horoscope"))
        || !intersects(
            &p.languages,
            profile_strings(u, "languages").iter().map(String::as_str),
        )
    {
        return false;
    }
    if !p.trait_labels.is_empty() {
        let key = trait_filter_key(text(u, "traitLabel"));
        if !p.trait_labels.iter().any(|v| trait_filter_key(v) == key) {
            return false;
        }
    }
    let mut fields = HashMap::new();
    for row in rows(u, "profileDetails").flat_map(|group| rows(group, "rows")) {
        fields
            .entry(text(row, "labelKey").to_lowercase())
            .or_insert_with(|| text(row, "value"));
    }
    let field = |key: &str| fields.get(key).copied().unwrap_or_default();
    includes(
        &p.genders,
        fields
            .get("profile.gender")
            .copied()
            .unwrap_or_else(|| text(u, "gender")),
    ) && intersects(&p.interests, field("profile.details.interest").split(','))
        && intersects(&p.values, field("profile.details.values").split(','))
        && includes(&p.smoking, field("profile.details.smoking"))
        && includes(&p.drinking, field("profile.details.drinking"))
        && includes(&p.workout, field("profile.details.workout"))
        && includes(&p.pets, field("profile.details.pets"))
        && includes(&p.family_plans, field("profile.details.familyplans"))
        && includes(&p.children, field("profile.details.children"))
        && includes(&p.love_styles, field("profile.details.lovestyle"))
        && includes(
            &p.communication_styles,
            field("profile.details.communicationstyle"),
        )
        && includes(
            &p.sexual_orientations,
            field("profile.details.sexualorientation"),
        )
        && includes(&p.religions, field("profile.details.religion"))
}
