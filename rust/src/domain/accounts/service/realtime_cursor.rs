use super::home_user_profile::{rows, text};
use mongodb::bson::{Bson, Document};
use myscoutee_base::{
    common::util::java_string_hash,
    domain::accounts::{count, profile_strings},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn decimal(v: Option<&Bson>) -> f64 {
    match v {
        Some(Bson::Double(n)) => *n,
        Some(Bson::Int32(n)) => *n as f64,
        Some(Bson::Int64(n)) => *n as f64,
        _ => 0.,
    }
}

pub(super) fn payment_totals(u: &Document) -> (Value, String) {
    let mut totals = json!({});
    // Objects.hash(outgoing, incoming, all) uses Map.hashCode and Double.hashCode.
    let mut hash = 1u32;
    for (key, name) in [
        ("paymentSpentTotals", "outgoing"),
        ("paymentIncomeTotals", "incoming"),
        ("paymentAllTotals", "all"),
    ] {
        let mut normalized = BTreeMap::new();
        if let Ok(values) = u.get_document(key) {
            let mut keys = values.keys().collect::<Vec<_>>();
            keys.sort();
            for k in keys {
                let currency = k.trim().to_uppercase();
                if currency.len() == 3 && currency.bytes().all(|c| c.is_ascii_uppercase()) {
                    normalized.insert(
                        currency,
                        (decimal(values.get(k)).max(0.) * 100.).round() / 100.,
                    );
                }
            }
        }
        let mut sum = 0u32;
        for (k, v) in &normalized {
            let bits = v.to_bits();
            sum = sum.wrapping_add(java_string_hash(k) as u32 ^ bits as u32 ^ (bits >> 32) as u32);
        }
        hash = hash.wrapping_mul(31).wrapping_add(sum);
        totals[name] = json!(normalized);
    }
    (totals, format!("{hash:x}"))
}

fn impressions_fingerprint(section: Option<&Document>) -> String {
    let Some(s) = section else {
        return String::new();
    };
    let traits = rows(s, "personalityTraits")
        .map(|t| {
            format!(
                "{}~{}~{}~{}",
                text(t, "id"),
                count(t, "percent"),
                count(t, "evidenceCount"),
                text(t, "lastRatedAtIso")
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let n = |k| count(s, k).to_string();
    let labels = |k| profile_strings(s, k).join(",");
    let src = [
        n("unreadCount"),
        format!("{:?}", decimal(s.get("averageRating"))),
        n("peopleMet"),
        n("totalEvents"),
        n("repeatCount"),
        n("noShowCount"),
        labels("vibeBadges"),
        labels("personalityBadges"),
        traits,
        labels("categoryBadges"),
    ]
    .join("|");
    format!("{:x}", java_string_hash(&src))
}

pub(super) fn realtime_cursor(
    u: &Document,
    menu: &mut Value,
    previous: &str,
    payment: String,
) -> String {
    let id = text(u, "userId");
    let escaped = id.replace(':', "%3A");
    let retained = previous
        .strip_prefix(&format!("{id}:"))
        .map(|suffix| format!("{escaped}:{suffix}"));
    let parts = retained
        .as_deref()
        .unwrap_or(previous)
        .trim()
        .split(':')
        .collect::<Vec<_>>();
    // Existing clients retain several versions of the cursor across application upgrades.
    let offset = [43, 42, 41, 40, 37, 36, 35, 29, 14]
        .into_iter()
        .find(|&v| parts.len() >= v + 2)
        .unwrap_or(10);
    let fingerprint = |role: &str| {
        impressions_fingerprint(
            u.get_document("impressions")
                .and_then(|d| d.get_document(role))
                .ok(),
        )
    };
    let host = fingerprint("host");
    let member = fingerprint("member");
    menu["impressionsHostChanged"] =
        (parts.len() >= offset + 2 && parts[offset].trim() != host).into();
    menu["impressionsMemberChanged"] =
        (parts.len() >= offset + 2 && parts[offset + 1].trim() != member).into();
    let mut cursor = vec![escaped];
    fn add(out: &mut Vec<String>, values: &Value, keys: &str) {
        out.extend(
            keys.split_whitespace()
                .map(|k| values[k].as_i64().unwrap_or(0).max(0).to_string()),
        )
    }
    add(
        &mut cursor,
        menu,
        "game chats invitations events hosting cars accommodation supplies tickets contacts feedback",
    );
    add(
        &mut cursor,
        &menu["chat"],
        "all event subEvent group service appSupport groupSupport contacts",
    );
    add(
        &mut cursor,
        &menu["event"],
        "all active pending invitations hosting drafts trash",
    );
    add(
        &mut cursor,
        &menu["asset"],
        "cars accommodation supplies tickets carsPending accommodationPending suppliesPending",
    );
    add(
        &mut cursor,
        &menu["feedbackCounts"],
        "ownEvents pending feedbacked removed",
    );
    add(
        &mut cursor,
        menu,
        "adminJobs adminMetrics paymentRefundsPending notifications",
    );
    cursor.extend([payment, host, member]);
    add(&mut cursor, menu, "contactRequestsPending");
    cursor.push("0".into());
    add(&mut cursor, &menu["chat"], "campaign cases");
    let mut pairs = menu["menuCounters"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.iter())
        .collect::<Vec<_>>();
    pairs.sort_by_key(|(k, _)| *k);
    let summary = pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(", ")
        .replace(':', "%3A");
    cursor.extend([format!("{{{summary}}}"), "0".into(), "0".into()]);
    cursor.join(":")
}
