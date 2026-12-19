use super::{
    event_ownership::stored_status,
    event_ticket::{synchronize_tickets, ticket_active, ticket_admin},
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{common::util::sortable_date, domain::accounts::profile_strings};
use myscoutee_base::{
    common::{first_non_blank, iso},
    domain::accounts::count,
};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
use uuid::Uuid;

pub struct Snapshot {
    pub event: Document,
    pub credential: Document,
}

fn field<'a>(d: &'a Document, k: &str) -> &'a str {
    d.get_str(k).unwrap_or_default().trim()
}

pub async fn ticket_snapshots(db: &Database, holders: &[String]) -> Result<Vec<Snapshot>> {
    if holders.is_empty() {
        return Ok(vec![]);
    }
    let mut tickets = db
        .collection::<Document>("eventTickets")
        .find(doc! {"holderUserId":{"$in":holders},"status":"A"})
        .await?;
    let mut active = HashMap::new();
    while let Some(ticket) = tickets.try_next().await? {
        let id = field(&ticket, "eventId");
        if !id.is_empty()
            && !field(&ticket, "code").is_empty()
            && !field(&ticket, "holderUserId").is_empty()
        {
            active.entry(id.to_owned()).or_insert(ticket);
        }
    }
    if active.is_empty() {
        return Ok(vec![]);
    }
    let ids = active.keys().cloned().collect::<Vec<_>>();
    let mut events = db
        .collection::<Document>("events")
        .find(doc! {
         "ownerUserId":{"$in":holders},"sourceId":{"$in":ids},"generated":{"$ne":true},
         "status":"A","ticketing":true,
        })
        .await?;
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Snapshot> = vec![];
    while let Some(event) = events.try_next().await? {
        let owner = field(&event, "ownerUserId");
        let id = field(&event, "sourceId");
        if owner.is_empty()
            || !field(&event, "cancelledAtIso").is_empty()
            || owner == field(&event, "creatorUserId")
            || profile_strings(&event, "admins").iter().any(|a| a == owner)
        {
            continue;
        }
        if let Some(&i) = index.get(id) {
            if sortable_date(field(&event, "updatedDate"))
                >= sortable_date(field(&out[i].event, "updatedDate"))
            {
                out[i].event = event
            }
        } else if let Some(credential) = active.remove(id) {
            index.insert(id.to_owned(), out.len());
            out.push(Snapshot { event, credential })
        }
    }
    Ok(out)
}

// Reconcile one participant's event copy and the event's physical tickets.
pub(super) async fn sync_participation(db: &Database, id: &str, uid: &str) -> Result<()> {
    if id.is_empty() || uid.is_empty() {
        return Ok(());
    }
    reconcile_participation(db, id, Some(uid)).await
}

pub(super) async fn reconcile_participation(
    db: &Database,
    id: &str,
    only: Option<&str>,
) -> Result<()> {
    let mut candidates = HashSet::new();
    if let Some(uid) = only {
        candidates.insert(uid.to_owned());
    }
    let events = db.collection::<Document>("events");
    let mut rows = events
        .find(doc! {"sourceId":id})
        .projection(doc! {"ownerUserId":1,"creatorUserId":1,"updatedDate":1})
        .await?;
    let mut preferred = None;
    let mut rank = None;
    while let Some(row) = rows.try_next().await? {
        let owner = field(&row, "ownerUserId");
        if only.is_none() {
            candidates.insert(owner.to_owned());
        }
        let value = (
            !owner.is_empty() && owner == field(&row, "creatorUserId"),
            sortable_date(field(&row, "updatedDate")),
        );
        if rank.is_none_or(|last| value >= last) {
            preferred = Some(row);
            rank = Some(value)
        }
    }
    let Some(preferred) = preferred else {
        return Ok(());
    };
    let Some(source) = events.find_one(doc! {"_id":preferred.get("_id")}).await? else {
        return Ok(());
    };
    let mut rows = db
        .collection::<Document>("activityMembers")
        .find(doc! {"ownerType":"event","ownerId":id})
        .projection(doc! {"userId":1,"status":1})
        .await?;
    let mut accepted = HashSet::new();
    let mut pending = HashSet::new();
    while let Some(row) = rows.try_next().await? {
        let key = field(&row, "userId");
        if key.is_empty() {
            continue;
        }
        match field(&row, "status") {
            "deleted" | "removed" | "suppressed" | "disqualified" => continue,
            "pending" => pending.insert(key.to_owned()),
            _ => accepted.insert(key.to_owned()),
        };
    }
    let creator = field(&source, "creatorUserId");
    if !creator.is_empty() {
        accepted.insert(creator.to_owned());
        pending.remove(creator);
    }
    let now = iso(OffsetDateTime::now_utc());
    if only.is_none() {
        candidates.extend(accepted.iter().cloned())
    }
    for uid in candidates.iter().map(String::as_str) {
        if uid.is_empty() || creator == uid {
            continue;
        }
        let eligible = accepted.contains(uid)
            && !ticket_admin(&source, uid)
            && source.get_bool("ticketing") == Ok(true)
            && ticket_active(&source);
        reconcile_overlay(
            db,
            &source,
            uid,
            eligible,
            accepted.len(),
            pending.len(),
            &now,
        )
        .await?;
    }
    synchronize_tickets(db, &source, &accepted, &now).await
}

async fn reconcile_overlay(
    db: &Database,
    source: &Document,
    uid: &str,
    eligible: bool,
    accepted: usize,
    pending: usize,
    now: &str,
) -> Result<()> {
    let events = db.collection::<Document>("events");
    let mut identity = doc! {"sourceId":source.get("sourceId"),"ownerUserId":uid};
    let previous = events.find_one(identity.clone()).await?;
    let new = previous.is_none();
    if new && !eligible {
        return Ok(());
    }
    let old = previous.unwrap_or_default();
    let mut patch = doc! {"ticketing":eligible,"approvalRequired":eligible&&source.get_bool("approvalRequired")==Ok(true)};
    let mut actor = uid;
    if eligible
        || stored_status(&old) != "T"
        || field(&old, "statusBeforeSuppression").is_empty()
        || stored_status(source) == "T"
    {
        overlay_fields(&mut patch, source, &old, uid, accepted, pending, now);
        actor = first_non_blank([
            field(source, "updatedUser"),
            field(&old, "updatedUser"),
            uid,
        ])
        .unwrap_or(uid);
    }
    if !new {
        if !patch.iter().any(|(key, value)| match key.as_str() {
            "admins"
            | "paymentDeadlineEnabled"
            | "paymentDeadlineHours"
            | "mingleConfiguration" => false,
            "unread" | "activity" | "acceptedMembers" | "pendingMembers" => {
                count(&old, key) != count(&patch, key)
            }
            "topics" => profile_strings(&old, key) != profile_strings(&patch, key),
            _ => old.get(key).unwrap_or(&Bson::Null) != value,
        }) {
            return Ok(());
        }
        identity.insert("_id", old.get("_id"));
    }
    // Java assigns the workspace from the creator in its before-convert listener.
    let creator = field(source, "creatorUserId");
    if !creator.is_empty() {
        let owner = db
            .collection::<Document>("users")
            .find_one(doc! {"userId":creator})
            .projection(doc! {"workspaceGroupId":1})
            .await?
            .unwrap_or_default();
        patch.insert("workspaceGroupId", owner.get("workspaceGroupId"));
    }
    patch.insert("updatedDate", now);
    patch.insert("updatedUser", actor);
    let mut update = doc! {"$set":patch};
    if new {
        let mut init = doc! {"subEventsEnabled":true};
        for k in "lifecycleWork refundEligibleUserIds feedbackOwnEventCounterUserIds policies slotTemplates upcomingSlots acceptedMemberUserIds pendingMemberUserIds invitedMemberUserIds pendingRequestMemberUserIds subEventDefinitions".split_whitespace(){init.insert(k,Bson::Array(vec![]));}
        update.insert("$setOnInsert", init);
    }
    events.update_one(identity, update).upsert(new).await?;
    Ok(())
}

fn overlay_fields(
    patch: &mut Document,
    source: &Document,
    old: &Document,
    uid: &str,
    accepted: usize,
    pending: usize,
    now: &str,
) {
    let key = field(old, "syncKey");
    patch.insert(
        "syncKey",
        if key.is_empty() {
            Uuid::new_v4().to_string()
        } else {
            key.to_owned()
        },
    );
    for k in "avatar title subtitle timeframe creatorName creatorInitials creatorGender creatorCity visibility blindMode imageUrl sourceLink location frequency".split_whitespace(){patch.insert(k,field(source,k));}
    for k in "creatorUserId expired locationCoordinates locationGeo capacityMin capacityMax capacityTotal paymentDeadlineHours paymentDeadlineEnabled pricing mingleConfiguration rating boost affinity".split_whitespace(){patch.insert(k,source.get(k));}
    for k in ["admins", "subEvents"] {
        patch.insert(k, source.get_array(k).cloned().unwrap_or_default());
    }
    for k in ["inviter", "startAtIso", "endAtIso"] {
        let fallback = if k == "endAtIso" {
            field(source, "startAtIso")
        } else {
            ""
        };
        patch.insert(k, first_non_blank([field(source, k), fallback]));
    }
    let status = match stored_status(source) {
        "A" => "A",
        "T" => "T",
        _ => "DR",
    };
    patch.insert("status", status);
    let stamp = first_non_blank([
        field(source, "trashedAtIso"),
        field(old, "trashedAtIso"),
        field(source, "updatedDate"),
    ]);
    patch.insert("trashedAtIso", stamp.filter(|_| status == "T"));
    patch.insert("distanceKm", Bson::Null);
    let mode = ["Tournament", "Mingle"]
        .into_iter()
        .find(|mode| field(source, "mode").eq_ignore_ascii_case(mode))
        .unwrap_or("Casual");
    patch.insert("mode", mode);
    patch.insert("autoInviter", source.get_bool("autoInviter") == Ok(true));
    patch.insert("unread", count(old, "unread") as i32);
    patch.insert("activity", count(source, "activity") as i32);
    patch.insert(
        "acceptedMembers",
        count(source, "acceptedMembers").max(accepted as i64) as i32,
    );
    patch.insert(
        "pendingMembers",
        count(source, "pendingMembers").max(pending as i64) as i32,
    );
    patch.insert("topics", profile_strings(source, "topics"));
    patch.insert(
        "createdDate",
        first_non_blank([field(old, "createdDate"), now]),
    );
    patch.insert(
        "createdUser",
        if old.is_empty() {
            uid
        } else {
            field(old, "createdUser")
        },
    );
}
