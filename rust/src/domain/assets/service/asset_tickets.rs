use crate::domain::events::service::event_participation_ticket::{Snapshot, ticket_snapshots};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{common::util::sortable_date, domain::accounts::profile_strings};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

pub(super) fn text<'a>(d: &'a Document, k: &str) -> &'a str {
    d.get_str(k).unwrap_or_default().trim()
}
pub(super) fn optional(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

pub(super) async fn summarize(
    db: &Database,
    collection: &str,
    key: &str,
    ids: HashSet<&str>,
    projection: Document,
) -> Result<HashMap<String, Document>> {
    let mut out = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let mut rows = db
        .collection::<Document>(collection)
        .find(doc! {key:{"$in":ids.into_iter().collect::<Vec<_>>()}})
        .projection(projection)
        .await?;
    while let Some(row) = rows.try_next().await? {
        out.insert(text(&row, key).to_owned(), row);
    }
    Ok(out)
}

pub async fn query_tickets(
    db: &Database,
    account: &str,
    order: &str,
    page: i32,
    size: i32,
) -> Result<(Vec<Value>, usize)> {
    if account.is_empty() {
        return Ok((vec![], 0));
    }
    let mut holders = vec![account.to_owned()];
    let mut profiles = db
        .collection::<Document>("users")
        .find(doc! {"accountUserId":account})
        .projection(doc! {"userId":1})
        .await?;
    while let Some(p) = profiles.try_next().await? {
        if let Some(id) = optional(text(&p, "userId")) {
            holders.push(id.to_owned())
        }
    }
    let mut snapshots = ticket_snapshots(db, &holders).await?;
    let past = order.trim().eq_ignore_ascii_case("past");
    let now = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
    snapshots.retain(|s| {
        let end = match sortable_date(text(&s.event, "endAtIso")) {
            0 => sortable_date(text(&s.event, "startAtIso")),
            n => n,
        };
        (end < now) == past
    });
    snapshots.sort_by_cached_key(|s| sortable_date(text(&s.event, "startAtIso")));
    if past {
        snapshots.reverse();
    }
    let total = snapshots.len();
    let size = size.max(1) as usize;
    let start = total.min((page.max(0) as usize).saturating_mul(size));
    let snapshots = &snapshots[start..total.min(start + size)];
    let ids = |key: &str| {
        snapshots
            .iter()
            .filter_map(|s| optional(text(&s.event, key)))
            .collect::<HashSet<_>>()
    };
    let owners = summarize(
        db,
        "users",
        "userId",
        ids("creatorUserId"),
        doc! {"userId":1,"name":1,"images":1},
    )
    .await?;
    let groups = summarize(
        db,
        "communityGroups",
        "_id",
        ids("workspaceGroupId"),
        doc! {"name":1},
    )
    .await?;
    let rows = snapshots
        .iter()
        .map(|s| {
            ticket(
                s,
                owners.get(text(&s.event, "creatorUserId")),
                groups.get(text(&s.event, "workspaceGroupId")),
            )
        })
        .collect();
    Ok((rows, total))
}

fn ticket(s: &Snapshot, owner: Option<&Document>, group: Option<&Document>) -> Value {
    let e = &s.event;
    let c = &s.credential;
    let creator = owner
        .and_then(|o| optional(text(o, "name")))
        .unwrap_or_else(|| text(e, "creatorName"));
    let avatar = owner.map(|o| {
        profile_strings(o, "images")
            .into_iter()
            .next()
            .unwrap_or_default()
    });
    let id = c
        .get_object_id("_id")
        .map(|v| v.to_hex())
        .unwrap_or_else(|_| text(c, "_id").to_owned());
    let mut rev = vec![id.as_str()];
    rev.extend(
        "code status issuedAtIso usedAtIso"
            .split_whitespace()
            .map(|k| text(c, k)),
    );
    rev.extend(
        "status title subtitle timeframe startAtIso endAtIso imageUrl visibility"
            .split_whitespace()
            .map(|k| text(e, k)),
    );
    rev.extend([creator, avatar.as_deref().unwrap_or_default()]);
    let distance = match e.get("distanceKm") {
        Some(Bson::Double(n)) => *n,
        Some(Bson::Int32(n)) => *n as f64,
        Some(Bson::Int64(n)) => *n as f64,
        _ => 0.0,
    };
    let start = optional(text(e, "startAtIso"));
    let initials = text(e, "creatorInitials");
    let name = group.and_then(|g| g.get_str("name").ok());
    // EventParticipationTicketService has already excluded creators and admins.
    let mut row = json!({
    "id":text(e,"sourceId"),"holderUserId":text(e,"ownerUserId"),"scanCode":c.get("code"),"usedAtIso":optional(text(c,"usedAtIso")),
    "type":"events","isAdmin":false,"detail":text(e,"timeframe"),"dateIso":start,"startAt":start,"endAt":optional(text(e,"endAtIso")),
    "distanceMetersExact":(distance*1000.).round().max(0.) as i32,"avatarInitials":initials,"creatorInitials":initials,
    "creatorName":creator,"creatorAvatarUrl":avatar,"revision":format!("{}:{}",rev.join("\u{1f}"),name.unwrap_or_default()),
    "workspaceGroupId":e.get("workspaceGroupId"),"workspaceGroupName":name,
    });
    for k in ["status", "title", "subtitle", "imageUrl", "visibility"] {
        row[k] = text(e, k).into()
    }
    row
}
