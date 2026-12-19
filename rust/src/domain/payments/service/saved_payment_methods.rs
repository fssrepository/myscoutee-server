use super::payment_simulator_registration_client::demo_provider;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};

pub async fn cards_available(db: &Database, demo: bool) -> Result<bool> {
    if demo
        && std::env::var("PAYMENT_SIMULATOR_ENABLED").is_ok_and(|v| v.eq_ignore_ascii_case("true"))
    {
        return Ok(matches!(
            demo_provider().await.ok().flatten().as_deref(),
            Some("stripe" | "barion")
        ));
    }
    let Some(provider) = provider_id(db).await? else {
        return Ok(false);
    };
    if !matches!(provider.as_str(), "stripe" | "barion") {
        return Ok(false);
    }
    let mut rows = db
        .collection::<Document>("paymentProviders")
        .find(doc! {"enabled":true})
        .projection(doc! {"_id":1})
        .await?;
    let mut count = 0;
    while let Some(p) = rows.try_next().await? {
        if !matches!(p.get_str("_id"), Ok("stripe" | "barion")) {
            return Ok(false);
        }
        count += 1;
    }
    Ok(count == 2)
}
pub(super) async fn provider_id(db: &Database) -> Result<Option<String>> {
    let Some(row) = db
        .collection::<Document>("deploymentConfigurations")
        .find_one(doc! {"_id":"deployment-configuration"})
        .projection(doc! {"payment.providerId":1})
        .await?
    else {
        return Ok(None);
    };
    let provider = row
        .get_document("payment")
        .and_then(|p| p.get_str("providerId"))
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    Ok(Some(provider))
}

use super::{
    event_checkout_basket::text,
    payment::{PaymentError, payment_id, resolve_payment_provider},
    payment_simulator_registration_client::{self as simulator, GatewayRegistration},
};
use axum::http::StatusCode;
use myscoutee_base::{
    common::{iso, mongo_id::value, parse_instant},
    domain::accounts::count,
};
use serde_json::{Value, json};
use std::hash::{DefaultHasher, Hash, Hasher};
use time::{Duration, OffsetDateTime};
use tokio::sync::Mutex;
use uuid::Uuid;

pub(super) const CARDS: &str = "savedPaymentMethods";
const REGISTRATIONS: &str = "paymentMethodRegistrations";
const ARTWORK: [&str; 6] = [
    "midnight", "emerald", "coral", "graphite", "orbit", "aurora",
];
type CardResult<T> = std::result::Result<T, PaymentError>;
pub(super) fn card_lock(uid: &str) -> &'static Mutex<()> {
    static LOCKS: [Mutex<()>; 256] = [const { Mutex::const_new(()) }; 256];
    let mut hash = DefaultHasher::new();
    uid.hash(&mut hash);
    &LOCKS[hash.finish() as usize % LOCKS.len()]
}
fn demo_simulator(demo: bool) -> bool {
    demo && std::env::var("PAYMENT_SIMULATOR_ENABLED").is_ok_and(|v| v.eq_ignore_ascii_case("true"))
}
fn expired(row: &Document, now: OffsetDateTime) -> bool {
    count(row, "expiryKey") < i64::from(now.year()) * 100 + i64::from(now.month() as u8)
}
fn optional<'a>(row: &'a Document, key: &str) -> Option<&'a str> {
    let v = text(row, key);
    (!v.is_empty()).then_some(v)
}
pub(super) fn saved_card(row: &Document) -> Value {
    let key = optional(row, "artworkKey");
    let mut dto = json!({"id":payment_id(row),"artworkKey":key,"artworkUrl":format!("/media/public?key=payment-cards/card-{}.webp",key.unwrap_or("null"))});
    for field in [
        "provider",
        "brand",
        "last4",
        "expiryMonth",
        "expiryYear",
        "cardholderName",
        "status",
        "createdAtIso",
        "updatedAtIso",
    ] {
        dto[field] = json!(row.get(field));
    }
    dto
}
fn registration_dto(row: &Document, card: Option<&Document>) -> Value {
    let url = if text(row, "status") == "pending" {
        optional(row, "gatewayPaymentUrl")
    } else {
        None
    };
    json!({"id":payment_id(row),"provider":row.get("provider"),"status":row.get("status"),"paymentUrl":url,"expiresAtIso":row.get("expiresAtIso"),"replacesPaymentMethodId":row.get("replacesPaymentMethodId"),"paymentMethod":card.map(saved_card)})
}

pub(super) async fn user_card(
    db: &Database,
    uid: &str,
    id: &str,
    active: bool,
) -> CardResult<Document> {
    if id.trim().is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let row = db
        .collection::<Document>(CARDS)
        .find_one(doc! {"_id":value(id.trim()),"userId":uid})
        .await?
        .ok_or(StatusCode::NOT_FOUND)?;
    if active && (text(&row, "status") != "active" || expired(&row, OffsetDateTime::now_utc())) {
        return Err(StatusCode::CONFLICT.into());
    }
    Ok(row)
}

pub async fn delete_card(db: &Database, uid: &str, id: &str, demo: bool) -> CardResult<()> {
    let _lock = card_lock(uid).lock().await;
    let row = user_card(db, uid, id, false).await?;
    if !matches!(text(&row, "status"), "active" | "expired") {
        return Err(StatusCode::CONFLICT.into());
    }
    if demo_simulator(demo) {
        let _ = simulator::simulator_request(
            reqwest::Method::DELETE,
            &[
                "payment-methods",
                text(&row, "provider"),
                text(&row, "providerPaymentMethodRef"),
            ],
            None,
        )
        .await;
    }
    let result=db.collection::<Document>(CARDS).update_one(doc!{"_id":value(&payment_id(&row)),"userId":uid,"status":{"$in":["active","expired"]}},doc!{"$set":{"status":"deleted","updatedAtIso":iso(OffsetDateTime::now_utc())},"$inc":{"version":1_i64}}).await?;
    if result.modified_count != 1 {
        return Err(StatusCode::CONFLICT.into());
    }
    Ok(())
}
fn registration_state(status: &str) -> &'static str {
    match status.trim().to_ascii_lowercase().as_str() {
        "pending" => "pending",
        "completed" => "completed",
        "cancelled" => "cancelled",
        "expired" => "expired",
        _ => "failed",
    }
}
fn registration_ttl() -> Duration {
    let raw = std::env::var("PAYMENT_REGISTRATION_TTL")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let raw = raw.strip_prefix("pt").unwrap_or(&raw);
    let mut amount = 0_i64;
    let mut total = 0_i64;
    for ch in raw.chars() {
        if let Some(n) = ch.to_digit(10) {
            amount = amount.saturating_mul(10).saturating_add(i64::from(n));
            continue;
        }
        let unit = match ch {
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return Duration::minutes(10),
        };
        total = total.saturating_add(amount.saturating_mul(unit));
        amount = 0;
    }
    if amount != 0 || total < 1 || total > i64::MAX / 1_000_000_000 {
        Duration::minutes(10)
    } else {
        Duration::seconds(total)
    }
}
async fn write_registration(
    db: &Database,
    mut row: Document,
    card: Option<&Document>,
) -> CardResult<Value> {
    let filter = doc! {"_id":payment_id(&row),"userId":text(&row,"userId"),"version":row.get("version").cloned()};
    row.insert("updatedAtIso", iso(OffsetDateTime::now_utc()));
    row.insert("version", count(&row, "version") + 1);
    let res = db
        .collection::<Document>(REGISTRATIONS)
        .replace_one(filter, &row)
        .await?;
    if res.modified_count != 1 {
        return Err(StatusCode::CONFLICT.into());
    }
    Ok(registration_dto(&row, card))
}

async fn complete_registration(
    db: &Database,
    reg: &Document,
    g: GatewayRegistration,
) -> CardResult<Document> {
    let uid = text(reg, "userId");
    let id = payment_id(reg);
    let cards = db.collection::<Document>(CARDS);
    let q = doc! {"registrationId":&id,"userId":uid};
    if let Some(existing) = cards.find_one(q.clone()).await? {
        return Ok(existing);
    }
    let token = g
        .provider_token
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or(StatusCode::BAD_REQUEST)?;
    let digits = g
        .last4
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_digit)
        .collect::<String>();
    let (year, month) = (
        g.expiry_year.unwrap_or_default(),
        g.expiry_month.unwrap_or_default(),
    );
    if digits.len() != 4 || !(2000..=2200).contains(&year) || !(1..=12).contains(&month) {
        return Err(StatusCode::BAD_GATEWAY.into());
    }
    let replaced = optional(reg, "replacesPaymentMethodId");
    let artwork = if let Some(original) = replaced {
        text(&user_card(db, uid, original, true).await?, "artworkKey").to_owned()
    } else {
        let active: Vec<Document> = cards
            .find(doc! {"userId":uid,"status":"active"})
            .projection(doc! {"artworkKey":1})
            .limit(ARTWORK.len() as i64)
            .await?
            .try_collect()
            .await?;
        if active.len() >= ARTWORK.len() {
            return Err(StatusCode::CONFLICT.into());
        }
        ARTWORK
            .into_iter()
            .find(|k| !active.iter().any(|row| text(row, "artworkKey") == *k))
            .ok_or(StatusCode::CONFLICT)?
            .to_owned()
    };
    let name = g
        .cardholder_name
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let name = String::from_utf16_lossy(&name.encode_utf16().take(64).collect::<Vec<_>>());
    let brand = g
        .brand
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("Card");
    let at = iso(OffsetDateTime::now_utc());
    let mut row = doc! {"_id":format!("pm_{}",Uuid::new_v4()),"version":0_i64,"userId":uid,"provider":text(reg,"provider"),"registrationId":id,"providerPaymentMethodRef":token,
    "brand":brand,"last4":digits,"expiryMonth":month,"expiryYear":year,"expiryKey":year*100+month,"cardholderName":name,
    "artworkKey":artwork,"status":"active","createdAtIso":&at,"updatedAtIso":&at};
    if let Some(original) = replaced {
        row.insert("replacesPaymentMethodId", original);
    }
    if let Err(e) = cards.insert_one(&row).await {
        use mongodb::error::{ErrorKind, WriteFailure};
        if matches!(e.kind.as_ref(),ErrorKind::Write(WriteFailure::WriteError(w)) if w.code==11000)
            && let Some(existing) = cards.find_one(q).await?
        {
            return Ok(existing);
        }
        return Err(e.into());
    }
    if let Some(original) = replaced {
        let result=cards.update_one(doc!{"_id":value(original),"userId":uid,"status":"active"},doc!{"$set":{"status":"replaced","replacedByPaymentMethodId":payment_id(&row),"updatedAtIso":at},"$inc":{"version":1_i64}}).await?;
        if result.modified_count != 1 {
            return Err(StatusCode::CONFLICT.into());
        }
    }
    Ok(row)
}

async fn refresh_registration(db: &Database, mut row: Document) -> CardResult<Value> {
    if let Some(id) = optional(&row, "completedPaymentMethodId") {
        let card = db
            .collection::<Document>(CARDS)
            .find_one(doc! {"_id":value(id),"userId":text(&row,"userId")})
            .await?;
        return Ok(registration_dto(&row, card.as_ref()));
    }
    if matches!(text(&row, "status"), "failed" | "expired" | "cancelled") {
        return Ok(registration_dto(&row, None));
    }
    let deadline =
        parse_instant(text(&row, "expiresAtIso")).ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let gateway = match simulator::registration(text(&row, "gatewayRegistrationId"), None).await {
        Ok(g) => g,
        Err(_) if deadline <= OffsetDateTime::now_utc() => {
            row.insert("status", "expired");
            row.remove("gatewayPaymentUrl");
            return write_registration(db, row, None).await;
        }
        Err(status) => return Err(status.into()),
    };
    let status = registration_state(gateway.status.as_deref().unwrap_or_default());
    row.insert("status", status);
    if status != "pending" {
        row.remove("gatewayPaymentUrl");
    }
    if status != "completed" {
        return write_registration(db, row, None).await;
    }
    let card = complete_registration(db, &row, gateway).await?;
    row.insert("completedPaymentMethodId", payment_id(&card));
    write_registration(db, row, Some(&card)).await
}

pub async fn card_registration(
    db: &Database,
    uid: &str,
    id: &str,
    demo: bool,
    callback: Option<&str>,
) -> CardResult<Value> {
    let id = id.trim();
    if id.is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let col = db.collection::<Document>(REGISTRATIONS);
    let owner;
    let uid = if let Some(reported) = callback {
        if registration_state(reported) == "pending" {
            return Err(StatusCode::BAD_REQUEST.into());
        }
        owner = col
            .find_one(doc! {"_id":id})
            .projection(doc! {"userId":1})
            .await?
            .ok_or(StatusCode::NOT_FOUND)?;
        text(&owner, "userId")
    } else {
        uid
    };
    let _lock = card_lock(uid).lock().await;
    let row = col
        .find_one(doc! {"_id":id,"userId":uid})
        .await?
        .ok_or(StatusCode::NOT_FOUND)?;
    if !demo && text(&row, "status") == "pending" {
        return Err(StatusCode::SERVICE_UNAVAILABLE.into());
    }
    refresh_registration(db, row).await
}
async fn pending_registration(
    db: &Database,
    uid: &str,
    demo: bool,
) -> CardResult<Option<Document>> {
    let col = db.collection::<Document>(REGISTRATIONS);
    let query = doc! {"userId":uid,"status":"pending"};
    let sort = doc! {"createdAtIso":-1};
    if demo_simulator(demo) {
        let mut rows = col.find(query.clone()).sort(sort.clone()).await?;
        while let Some(row) = rows.try_next().await? {
            // The list remains available during a simulator outage.
            let _ = refresh_registration(db, row).await;
        }
    }
    Ok(col.find_one(query).sort(sort).await?)
}

pub async fn begin_registration(
    db: &Database,
    uid: &str,
    demo: bool,
    provider: &str,
    replaces: &str,
) -> CardResult<Value> {
    if !demo_simulator(demo) {
        return Err(StatusCode::SERVICE_UNAVAILABLE.into());
    }
    let _lock = card_lock(uid).lock().await;
    if pending_registration(db, uid, demo).await?.is_some() {
        return Err(StatusCode::CONFLICT.into());
    }
    let active = match resolve_payment_provider(db, demo, provider).await {
        Err(PaymentError::ProviderChanged(_, None)) => {
            return Err(StatusCode::SERVICE_UNAVAILABLE.into());
        }
        other => other?,
    };
    let replaces = replaces.trim();
    if !replaces.is_empty() {
        user_card(db, uid, replaces, true).await?;
    } else if db
        .collection::<Document>(CARDS)
        .count_documents(doc! {"userId":uid,"status":"active"})
        .limit(ARTWORK.len() as u64)
        .await?
        >= ARTWORK.len() as u64
    {
        return Err(StatusCode::CONFLICT.into());
    }
    let now = OffsetDateTime::now_utc();
    let now = now
        .replace_nanosecond(now.nanosecond() / 1_000_000 * 1_000_000)
        .unwrap();
    let id = format!("pmreg_{}", Uuid::new_v4());
    let expires = iso(now + registration_ttl());
    let mut row = doc! {"_id":&id,"version":0_i64,"userId":uid,"provider":&active,"status":"pending","createdAtIso":iso(now),"updatedAtIso":iso(now),"expiresAtIso":&expires};
    if !replaces.is_empty() {
        row.insert("replacesPaymentMethodId", replaces);
    }
    db.collection::<Document>(REGISTRATIONS)
        .insert_one(&row)
        .await?;
    let request = json!({"registration_id":id,"user_reference":uid,"provider":active,"expires_at":expires,"callback_url":std::env::var("PAYMENT_SIMULATOR_REGISTRATION_CALLBACK_URL").unwrap_or_default()});
    let g = match simulator::registration(&id, Some(request)).await {
        Ok(g) => g,
        Err(status) => {
            row.insert("status", "failed");
            let _ = write_registration(db, row, None).await;
            return Err(status.into());
        }
    };
    row.insert("gatewayRegistrationId", g.id);
    row.insert(
        "gatewayPaymentUrl",
        g.url.as_deref().unwrap_or_default().trim(),
    );
    row.insert(
        "status",
        registration_state(g.status.as_deref().unwrap_or_default()),
    );
    write_registration(db, row, None).await
}
pub async fn saved_cards(
    db: &Database,
    uid: &str,
    demo: bool,
    page: i32,
    size: i32,
) -> CardResult<Value> {
    let _lock = card_lock(uid).lock().await;
    let pending = pending_registration(db, uid, demo).await?;
    let mut current = None;
    let mut can_add = false;
    if demo_simulator(demo)
        && let Ok(config) = simulator::configuration().await
    {
        let provider = config.provider.trim().to_ascii_lowercase();
        if matches!(provider.as_str(), "stripe" | "barion" | "none") {
            can_add = config.connected && provider != "none";
            current = Some(provider);
        }
    }
    let mut rows: Vec<Document> = db
        .collection::<Document>(CARDS)
        .find(doc! {"userId":uid,"status":{"$in":["active","expired"]}})
        .projection(doc! {"providerPaymentMethodRef":0})
        .await?
        .try_collect()
        .await?;
    let now = OffsetDateTime::now_utc();
    let rank = |row: &Document| {
        if text(row, "status") == "expired" || expired(row, now) {
            2
        } else if current
            .as_ref()
            .is_some_and(|p| !text(row, "provider").eq_ignore_ascii_case(p))
        {
            1
        } else {
            0
        }
    };
    rows.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| text(b, "createdAtIso").cmp(text(a, "createdAtIso")))
            .then_with(|| payment_id(a).cmp(&payment_id(b)))
    });
    let active = rows
        .iter()
        .filter(|row| text(row, "status") == "active")
        .count();
    let size = size.clamp(1, ARTWORK.len() as i32) as usize;
    let page = page.max(0) as usize;
    let start = page.saturating_mul(size).min(rows.len());
    let end = (start + size).min(rows.len());
    let items = rows[start..end].iter().map(saved_card).collect::<Vec<_>>();
    Ok(
        json!({"items":items,"total":rows.len(),"nextCursor":(end<rows.len()).then(||(page+1).to_string()),"canAdd":can_add&&active<ARTWORK.len()&&pending.is_none(),"pendingRegistration":pending.as_ref().map(|r|registration_dto(r,None)),"currentProvider":current}),
    )
}
