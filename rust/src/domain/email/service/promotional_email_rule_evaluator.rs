use super::scheduled_message_worker::text;
use mongodb::bson::{Bson, Document};
use myscoutee_base::{
    common::parse_instant,
    domain::{accounts::count, email::Variables, localization::Catalog},
};
use std::collections::HashMap;
use time::OffsetDateTime;
fn country_code(user: &Document) -> String {
    text(user, "partitionKey")
        .strip_prefix("country:")
        .unwrap_or_default()
        .trim()
        .to_uppercase()
}
pub(super) fn qualifies(user: &Document, rule: &Document, now: OffsetDateTime) -> bool {
    let profile = text(user, "profileStatus").to_ascii_lowercase();
    if matches!(
        text(user, "status").to_ascii_uppercase().as_str(),
        "I" | "D"
    ) || matches!(profile.as_str(), "inactive" | "deleted")
        || (rule.get_bool("requirePublicProfile") == Ok(true)
            && !profile.is_empty()
            && profile != "public")
    {
        return false;
    }
    if let Ok(targets) = rule.get_array("countryCodes") {
        let code = country_code(user);
        let mut codes = targets
            .iter()
            .filter_map(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .peekable();
        if codes.peek().is_some() && !codes.any(|v| v.eq_ignore_ascii_case(&code)) {
            return false;
        }
    }
    let present = |k: &str| rule.get(k).is_some_and(|v| v != &Bson::Null);
    let matches = |low: &str, high: &str, value: i64| {
        (!present(low) || value >= count(rule, low))
            && (!present(high) || value <= count(rule, high))
    };
    let empty = Document::new();
    let activity = user.get_document("activities").unwrap_or(&empty);
    if !matches(
        "minProfileCompletion",
        "maxProfileCompletion",
        count(user, "completion"),
    ) || !matches("minEventCount", "maxEventCount", count(activity, "events"))
        || !matches(
            "minHostingCount",
            "maxHostingCount",
            count(activity, "hosting"),
        )
    {
        return false;
    }
    let inactive = present("minInactiveDays") || present("maxInactiveDays");
    let mut latest = None;
    for device in user
        .get_array("devices")
        .into_iter()
        .flatten()
        .filter_map(|d| d.as_document())
    {
        if rule.get_bool("requireMissingRegisteredDevice") == Ok(true)
            && device.get_bool("notificationsEnabled") != Ok(false)
            && (!text(device, "firebaseToken").is_empty()
                || !text(device, "huaweiToken").is_empty())
        {
            return false;
        }
        if inactive {
            latest = latest.max(
                parse_instant(text(device, "lastSeenAtIso"))
                    .or_else(|| parse_instant(text(device, "lastRegisteredAtIso"))),
            );
        }
    }
    latest.map_or_else(
        || !present("maxInactiveDays"),
        |at| {
            matches(
                "minInactiveDays",
                "maxInactiveDays",
                (now - at).whole_days().max(0),
            )
        },
    )
}

pub(super) fn campaign_variables(
    rule: &Document,
    user: &Document,
    base: &str,
    countries: &HashMap<String, String>,
    branding: &Variables,
    labels: &Catalog,
) -> Variables {
    let label = |key: &str| labels.message("en", key).unwrap_or_default();
    let name = text(user, "name");
    let first = name
        .split(' ')
        .next()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| label("email.campaign.greeting"));
    let city = if text(user, "city").is_empty() {
        label("email.campaign.area")
    } else {
        text(user, "city")
    };
    let code = country_code(user);
    let country = if code.is_empty() {
        label("email.campaign.country")
    } else {
        countries.get(&code).unwrap_or(&code)
    };
    let completion = count(user, "completion").to_string();
    let key = text(rule, "ruleKey");
    let path = text(rule, "ctaPath");
    let mut url = if path.starts_with("https://") || path.starts_with("http://") {
        path.to_owned()
    } else {
        format!(
            "{base}/{}",
            if path.is_empty() {
                "game"
            } else {
                path.strip_prefix('/').unwrap_or(path)
            }
        )
    };
    url.push(if url.contains('?') { '&' } else { '?' });
    url.push_str(&format!(
        "utm_source=email&utm_medium=promotional&utm_campaign={key}"
    ));
    let mut vars = Variables::new();
    for (k, v) in [
        ("firstName", first),
        ("fullName", name),
        ("city", city),
        ("countryCode", &code),
        ("countryName", country),
        ("completion", &completion),
        ("ctaUrl", &url),
        ("ruleKey", key),
        ("user_id", text(user, "userId")),
        ("user_name", name),
        ("user_first_name", first),
        ("user_email", text(user, "email")),
        ("user_city", city),
        ("user_country_code", &code),
        ("user_country_name", country),
        ("completion_percent", &completion),
        ("profile_completion", &completion),
        ("cta_url", &url),
        ("campaign_rule_key", key),
    ] {
        vars.insert(k.to_owned(), Some(v.to_owned()));
    }
    if let Ok(overrides) = rule.get_document("templateVariables") {
        for k in overrides.keys() {
            let field = k.trim().strip_prefix('@').unwrap_or(k.trim());
            let field = if field.len() > 4 && field.starts_with("{{") && field.ends_with("}}") {
                field[2..field.len() - 2].trim()
            } else {
                field
            };
            if !field.is_empty() {
                vars.insert(field.into(), Some(text(overrides, k).into()));
            }
        }
    }
    vars.extend(branding.clone());
    let cta = ["cta_label", "ctaLabel"]
        .iter()
        .filter_map(|k| vars.get(*k).and_then(|v| v.as_deref()))
        .find(|v| !v.is_empty() && !v.eq_ignore_ascii_case("open"))
        .map(str::to_owned)
        .unwrap_or_else(|| {
            label("email.campaign.open").replace(
                "{product}",
                vars.get("productName")
                    .and_then(|v| v.as_deref())
                    .unwrap_or_default(),
            )
        });
    vars.insert("cta_label".into(), Some(cta.clone()));
    vars.insert("ctaLabel".into(), Some(cta));
    vars
}
