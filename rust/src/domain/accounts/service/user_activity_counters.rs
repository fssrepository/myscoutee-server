use super::home_user_profile::text;
use crate::domain::events::service::{
    event_ownership::{normalized_status, stored_status},
    event_participation_ticket::ticket_snapshots,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{first_non_blank, parse_exact_instant},
    domain::accounts::profile_strings,
};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

#[derive(Default)]
struct Counts {
    all: i32,
    active: i32,
    pending: i32,
    invitations: i32,
    hosting: i32,
    drafts: i32,
    trash: i32,
    watchlist: i32,
}

fn event_bucket_counts(
    user: &str,
    documents: &[Document],
    deleted: &HashSet<String>,
    suppressed: &HashSet<String>,
    now: OffsetDateTime,
) -> Counts {
    struct Choice<'a> {
        score: u8,
        row: &'a Document,
        trashed: bool,
        hosting: bool,
        active: bool,
        status: String,
    }
    let mut counts = Counts::default();
    let mut records = HashMap::<&str, Choice>::new();
    let mut canonical = HashSet::new();
    let mut overlay = HashSet::new();
    for row in documents {
        let source = text(row, "sourceId");
        if source.is_empty() {
            continue;
        }
        let owner = text(row, "ownerUserId");
        let creator = text(row, "creatorUserId");
        let admins = profile_strings(row, "admins");
        let hosts =
            |uid: &str| !uid.is_empty() && (uid == creator || admins.iter().any(|a| a == uid));
        let status = normalized_status(stored_status(row));
        let trashed = status == "T";
        let active = status.is_empty() || status == "A";
        if !trashed && hosts(owner) {
            canonical.insert(source);
        }
        if owner == user && trashed && !text(row, "statusBeforeSuppression").is_empty() {
            overlay.insert(source);
        }
        let score = u8::from(user == owner) * 64
            + u8::from(!trashed) * 16
            + u8::from(hosts(creator)) * 8
            + u8::from(active) * 2
            + u8::from(!admins.is_empty());
        if records.get(source).is_none_or(|old| score > old.score) {
            records.insert(
                source,
                Choice {
                    score,
                    row,
                    trashed,
                    hosting: hosts(user),
                    active,
                    status,
                },
            );
        }
    }
    for (source, c) in records {
        if deleted.contains(source)
            || suppressed.contains(source) && canonical.contains(source) && overlay.contains(source)
            || c.trashed && c.hosting
        {
            counts.trash += 1;
            continue;
        }
        if c.trashed {
            continue;
        }
        let row = c.row;
        if first_non_blank([text(row, "endAtIso"), text(row, "startAtIso")])
            .and_then(parse_exact_instant)
            .is_some_and(|end| end <= now)
        {
            continue;
        }
        let includes = |key: &str| profile_strings(row, key).iter().any(|id| id == user);
        let review = matches!(c.status.as_str(), "B" | "UR");
        if includes("invitedMemberUserIds") {
            counts.invitations += 1
        } else if c.hosting {
            counts.hosting += 1;
            if !c.active {
                counts.drafts += 1
            }
            if review {
                counts.pending += 1
            }
        } else if review || includes("pendingRequestMemberUserIds") {
            counts.pending += 1
        } else if c.active || includes("acceptedMemberUserIds") {
            counts.active += 1
        } else {
            continue;
        }
        counts.all += 1;
    }
    counts
}

async fn event_counts(db: &Database, user: &str) -> Result<Counts> {
    let now = OffsetDateTime::now_utc();
    let filter = doc! {"generated":{"$ne":true},"sourceId":{"$exists":true,"$ne":""},"$or":[{"ownerUserId":user},{"admins":user},{"acceptedMemberUserIds":user},{"invitedMemberUserIds":user,"status":"A"},{"pendingRequestMemberUserIds":user}]};
    let events = db.collection::<Document>("events");
    let mut direct = events
        .find(filter)
        .projection(doc! {"sourceId":1,"parentEventId":1})
        .await?;
    let mut ids = HashSet::new();
    while let Some(row) = direct.try_next().await? {
        if let Some(id) = first_non_blank([text(&row, "parentEventId"), text(&row, "sourceId")]) {
            ids.insert(id.to_owned());
        }
    }
    let mut members = db
        .collection::<Document>("activityMembers")
        .find(doc! {"ownerType":"event","userId":user})
        .projection(
            doc! {"ownerId":1,"status":1,"suppressionRootOwnerId":1,"statusBeforeSuppression":1},
        )
        .await?;
    let mut deleted = HashSet::new();
    let mut suppressed = HashSet::new();
    while let Some(m) = members.try_next().await? {
        let id = text(&m, "ownerId");
        if id.is_empty() {
            continue;
        }
        match text(&m, "status").to_ascii_lowercase().as_str() {
            "deleted" | "d" => {
                deleted.insert(id.to_owned());
            }
            "suppressed"
                if id == text(&m, "suppressionRootOwnerId")
                    && !text(&m, "statusBeforeSuppression").is_empty() =>
            {
                suppressed.insert(id.to_owned());
            }
            _ => continue,
        }
        ids.insert(id.to_owned());
    }
    let docs: Vec<Document> = if ids.is_empty() {
        vec![]
    } else {
        events.find(doc!{"sourceId":{"$in":ids.into_iter().collect::<Vec<_>>()}}).projection(doc!{"sourceId":1,"creatorUserId":1,"ownerUserId":1,"admins":1,"status":1,"statusBeforeSuppression":1,"startAtIso":1,"endAtIso":1,"invitedMemberUserIds":1,"acceptedMemberUserIds":1,"pendingRequestMemberUserIds":1}).await?.try_collect().await?
    };
    let mut counts = event_bucket_counts(user, &docs, &deleted, &suppressed, now);
    let mut watched = db
        .collection::<Document>("eventWatchSubscriptions")
        .find(doc! {"userId":user})
        .projection(doc! {"eventId":1})
        .await?;
    let mut watch = HashSet::new();
    while let Some(w) = watched.try_next().await? {
        let id = text(&w, "eventId");
        if !id.is_empty() {
            watch.insert(id.to_owned());
        }
    }
    counts.watchlist = watch.len() as i32;
    Ok(counts)
}

pub async fn refresh_event_counters(db: &Database, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let users = db.collection::<Document>("users");
    let mut rows = users
        .find(doc! {"userId":{"$in":ids}})
        .projection(doc! {"userId":1,"accountUserId":1})
        .await?;
    let mut affected = HashSet::new();
    while let Some(u) = rows.try_next().await? {
        for key in ["userId", "accountUserId"] {
            let id = text(&u, key);
            if !id.is_empty() {
                affected.insert(id.to_owned());
            }
        }
    }
    for user in affected {
        let c = event_counts(db, &user).await?;
        let mut profiles = users
            .find(doc! {"accountUserId":&user})
            .projection(doc! {"userId":1})
            .await?;
        let mut holders = vec![user.clone()];
        while let Some(p) = profiles.try_next().await? {
            holders.push(text(&p, "userId").to_owned())
        }
        let tickets = ticket_snapshots(db, &holders).await?.len() as i32;
        let fields = doc! {"activities.invitations":c.invitations,"activities.events":c.active,"activities.hosting":c.hosting,"activities.tickets":tickets,"activities.asset.tickets":tickets,"activities.event.all":c.all,"activities.event.active":c.active,"activities.event.pending":c.pending,"activities.event.invitations":c.invitations,"activities.event.hosting":c.hosting,"activities.event.drafts":c.drafts,"activities.event.trash":c.trash,"activities.event.watchlist":c.watchlist};
        users
            .update_one(doc! {"userId":user}, doc! {"$set":fields})
            .await?;
    }
    Ok(())
}

pub async fn refresh_event_source_counters(
    db: &Database,
    id: &str,
) -> std::result::Result<(), axum::http::StatusCode> {
    let mut events = db
        .collection::<Document>("events")
        .find(doc! {"sourceId":id})
        .projection(doc! {"ownerUserId":1,"creatorUserId":1,"admins":1})
        .await
        .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
    let mut ids = HashSet::new();
    let mut creators = HashSet::new();
    while let Some(event) = events
        .try_next()
        .await
        .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?
    {
        if let Ok(uid) = event.get_str("creatorUserId") {
            creators.insert(uid.to_owned());
        }
        for k in ["ownerUserId", "creatorUserId"] {
            if let Ok(uid) = event.get_str(k) {
                ids.insert(uid.to_owned());
            }
        }
        ids.extend(profile_strings(&event, "admins"));
    }
    let mut members = db
        .collection::<Document>("activityMembers")
        .find(doc! {"ownerType":"event","ownerId":id})
        .projection(doc! {"userId":1})
        .await
        .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
    while let Some(member) = members
        .try_next()
        .await
        .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?
    {
        if let Ok(uid) = member.get_str("userId") {
            ids.insert(uid.to_owned());
        }
    }
    refresh_event_counters(db, &ids.into_iter().collect::<Vec<_>>())
        .await
        .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
    crate::domain::feedback::service::feedback_eligibility::sync_feedback_eligibility(
        db,
        &[id.to_owned()],
        OffsetDateTime::now_utc(),
    )
    .await
    .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
    super::organizer_following::refresh_for_organizers(db, &creators).await
}

pub async fn stored_event_counters(db: &Database, uid: &str) -> Result<serde_json::Value> {
    let row = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":uid})
        .projection(doc! {"activities.event":1})
        .await?
        .unwrap_or_default();
    let empty = Document::new();
    let event = row
        .get_document("activities")
        .and_then(|a| a.get_document("event"))
        .unwrap_or(&empty);
    Ok(myscoutee_base::domain::accounts::counters(
        event,
        "all active pending invitations hosting drafts trash watchlist",
    ))
}

pub async fn refresh_asset_counters(db: &Database, owner: &str) -> Result<()> {
    if owner.is_empty() {
        return Ok(());
    }
    let mut assets = db
        .collection::<Document>("assets")
        .find(doc! {"ownerUserId":owner})
        .projection(doc! {"type":1,"status":1,"requests.status":1,"requests.requestKind":1})
        .await?;
    let mut totals = [(0_i32, 0_i32); 3];
    while let Some(asset) = assets.try_next().await? {
        if matches!(
            normalized_status(text(&asset, "status")).as_str(),
            "UR" | "B" | "D" | "I" | "T"
        ) {
            continue;
        }
        let index = match text(&asset, "type") {
            "Transport" => 0,
            "Accommodation" => 1,
            "Supplies" => 2,
            _ => continue,
        };
        totals[index].0 += 1;
        totals[index].1 += asset
            .get_array("requests")
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_document())
            .filter(|row| {
                text(row, "status").eq_ignore_ascii_case("pending")
                    && !text(row, "requestKind").eq_ignore_ascii_case("manual")
            })
            .count() as i32;
    }
    let mut fields = Document::new();
    for (name, (total, pending)) in ["cars", "accommodation", "supplies"]
        .into_iter()
        .zip(totals)
    {
        fields.insert(format!("activities.{name}"), total);
        fields.insert(format!("activities.asset.{name}"), total);
        fields.insert(format!("activities.asset.{name}Pending"), pending);
    }
    db.collection::<Document>("users")
        .update_one(doc! {"userId":owner}, doc! {"$set":fields})
        .await?;
    Ok(())
}
