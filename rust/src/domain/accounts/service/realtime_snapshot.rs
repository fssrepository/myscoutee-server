use super::{
    home_user_profile::{menu_counters, text},
    impressions::impressions,
    profile_menu_counters::activities,
    realtime_cursor::{payment_totals, realtime_cursor},
};
use crate::domain::{
    assets::service::asset_tickets::query_tickets,
    content::service::content_moderation::snapshot,
    payments::service::{
        exchange_rate_store::display_euro_rates, saved_payment_methods::cards_available,
    },
    platform::service::job_group_scope::job_group,
};
use mongodb::{
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::domain::accounts::{
    auth::Authenticated, count, profile_strings, realtime_snapshot,
};
use serde_json::{Value, json};

pub async fn realtime(a: &Authenticated, cursor: &str) -> Result<Option<Value>> {
    let Some(u) = a.principal.user.as_ref() else {
        return Ok(None);
    };
    let mut result = realtime_snapshot(u);
    let mut account = None;
    result["accountCounters"] = Value::Null;
    let account_id = text(u, "accountUserId");
    if !account_id.is_empty() {
        account =
            a.db.collection::<Document>("users")
                .find_one(doc! {"userId":account_id})
                .await?;
        if let Some(parent) = &account {
            result["accountCounters"] = menu_counters(parent, parent, &activities(parent))
        }
    }
    let empty = Document::new();
    let parent = if account_id.is_empty() {
        u
    } else {
        account.as_ref().unwrap_or(&empty)
    };
    let mut menu = menu_counters(u, parent, &activities(u));
    let (totals, fingerprint) = payment_totals(u);
    result["cursor"] = realtime_cursor(u, &mut menu, cursor, fingerprint).into();
    result["paymentTotals"] = totals;
    result["counters"] = menu;
    result["impressions"] = impressions(&a.db, u).await?;
    let (tickets, total) =
        query_tickets(&a.db, &a.principal.actor.user_id, "upcoming", 0, 18).await?;
    result["offlineTicketSnapshot"] = serde_json::json!({"items":tickets, "total":total});
    let following = u.get_document("following").unwrap_or(&empty);
    result["following"] = json!({"organizerIds":profile_strings(following,"organizerIds"),"eventCount":count(following,"eventCount"),"nextExpiryAtIso":following.get("nextExpiryAtIso")});
    result["feedCounters"] = if let Ok(feed) = u.get_document("feedCounters") {
        json!({"revision":feed.get("revision"),"counts":feed.get("counts")})
    } else {
        json!({"revision":0,"counts":{}})
    };
    result["contentModeration"] = if text(u, "hostTier").eq_ignore_ascii_case("admin")
        || text(u, "statusText").eq_ignore_ascii_case("admin workspace")
        || matches!(text(u, "userId"), "admin-demo-ava" | "admin-demo-noel")
    {
        snapshot(&a.db, None).await?
    } else {
        Value::Null
    };
    let group = job_group(&a.db, u).await?;
    let (codes, rates) = display_euro_rates(&a.db, group).await?;
    result["paymentCurrencies"] = json!(codes);
    result["paymentExchangeRates"] = json!(rates);
    result["paymentSummaryCurrency"] = match text(u, "summaryCurrency") {
        "" => "EUR",
        currency => currency,
    }
    .into();
    result["paymentCardsAvailable"] = cards_available(&a.db, a.demo).await?.into();
    Ok(Some(result))
}
