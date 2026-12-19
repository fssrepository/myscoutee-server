use mongodb::bson::Document;
use myscoutee_base::domain::accounts::{count, counters};
use serde_json::{Value, json};

pub(super) fn activities(u: &Document) -> Value {
    let empty = Document::new();
    let a = u.get_document("activities").unwrap_or(&empty);
    let mut out = counters(
        a,
        "game chats invitations events hosting cars accommodation supplies tickets contacts feedback adminJobs adminMetrics notifications",
    );
    out["chat"] = counters(
        a.get_document("chat").unwrap_or(&empty),
        "all event subEvent group service appSupport groupSupport contacts campaign cases",
    );
    out["event"] = counters(
        a.get_document("event").unwrap_or(&empty),
        "all active pending invitations hosting drafts trash watchlist",
    );
    out["asset"] = counters(
        a.get_document("asset").unwrap_or(&empty),
        "cars accommodation supplies tickets carsPending accommodationPending suppliesPending",
    );
    out["feedbackCounts"] = counters(
        a.get_document("feedbackCounts").unwrap_or(&empty),
        "ownEvents pending feedbacked removed",
    );
    out["chat"]["supportCases"] = counters(
        a.get_document("chat")
            .and_then(|c| c.get_document("supportCases"))
            .unwrap_or(&empty),
        "pending warned picked solved blocked all",
    );
    for k in ["paymentRefundsPending", "contactRequestsPending"] {
        out[k] = count(u, k).into()
    }
    out
}

pub(super) fn module_counters(u: &Document, account: &Document, menu: &Value) -> Value {
    let mut values = json!({});
    if u.is_empty() {
        return values;
    }
    for profile in [account, u] {
        if let Ok(d) = profile.get_document("menuCounters") {
            for k in d.keys() {
                values[k] = count(d, k).into()
            }
        }
    }
    let n = |v: &Value| v.as_i64().unwrap_or(0);
    let mut advanced = n(&values["groups_hosting"])
        + n(&values["groups_participation"])
        + u.get_document("following")
            .map(|v| count(v, "eventCount"))
            .unwrap_or(0);
    if let Ok(feed) = u
        .get_document("feedCounters")
        .and_then(|d| d.get_document("counts"))
    {
        for k in feed.keys() {
            advanced += count(feed, k)
        }
    }
    for k in "paymentRefundsPending game cars accommodation supplies tickets".split_whitespace() {
        advanced += n(&menu[k])
    }
    advanced += (n(&menu["chats"]) - n(&menu["chat"]["event"])).max(0) + n(&menu["event"]["all"]);
    advanced += if u
        .get_document("activities")
        .and_then(|a| a.get_document("feedbackCounts"))
        .is_err()
    {
        n(&menu["feedback"])
    } else {
        n(&menu["feedbackCounts"]["pending"]) + n(&menu["feedbackCounts"]["ownEvents"])
    };
    values["datingAdvanced"] = advanced.min(i32::MAX as i64).into();
    values
}
