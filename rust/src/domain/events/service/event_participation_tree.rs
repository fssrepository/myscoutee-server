use super::{
    activities_members::{
        event_rank, invitation, member_event, member_id, member_snapshot, refresh_event_members,
        role_of, status, text,
    },
    activity_tournament_group_counter::{literal, sync_tournament_parent},
    event_invite_notification::{notify_event_member_status, notify_join_request_changed},
    event_member_actions::{EventMemberStatus, member_display_name},
    event_member_invites::event_join_lock,
    event_member_removal::{EventRemoval, removal_audience},
    event_participation_ticket::sync_participation,
    event_slot_read_model::refresh_event_slots,
    event_waitlist::refresh_with_waitlist,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc, oid::ObjectId},
    options::{DeleteOneModel, InsertOneModel, UpdateOneModel, WriteModel},
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, iso, sortable_date},
    domain::{
        accounts::{count, profile_strings},
        notifications::{NotificationDelivery, service::user_notification::Inbox},
    },
};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
use uuid::Uuid;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

async fn participation_tree(
    db: &Database,
    id: &str,
    uid: &str,
) -> mongodb::error::Result<Vec<Document>> {
    participant_trees(db, id, &[uid.to_owned()]).await
}
async fn participant_trees(
    db: &Database,
    id: &str,
    users: &[String],
) -> mongodb::error::Result<Vec<Document>> {
    db.collection::<Document>("activityMembers").find(doc!{"userId":{"$in":users},"$or":[{"ownerType":"event","ownerId":id},{"ownerType":{"$in":["event","subEvent","group"]},"ownerId":{"$regex":format!("^{}:",literal(id))}}]}).await?.try_collect().await
}

async fn participation_events(
    db: &Database,
    ids: &[String],
) -> mongodb::error::Result<HashMap<String, Vec<Document>>> {
    let mut rows = db
        .collection::<Document>("events")
        .find(doc! {"sourceId":{"$in":ids}})
        .await?;
    let mut result = HashMap::<String, Vec<Document>>::new();
    while let Some(row) = rows.try_next().await? {
        result
            .entry(text(&row, "sourceId").into())
            .or_default()
            .push(row);
    }
    Ok(result)
}

async fn leave_successor(
    db: &Database,
    event: &Document,
    current: &Document,
    uid: &str,
) -> mongodb::error::Result<(String, bool)> {
    let creator = text(event, "creatorUserId");
    let managers = HashSet::new();
    if status(current) != "accepted"
        || creator != uid && role_of(current, event, &managers) != "Admin"
    {
        return Ok((String::new(), true));
    }
    let candidates: Vec<_> = db
        .collection::<Document>("activityMembers")
        .find(doc! {"ownerType":"event","ownerId":event.get("sourceId"),"userId":{"$ne":uid}})
        .await?
        .try_collect()
        .await?;
    let successor = candidates
        .iter()
        .filter(|row| {
            status(row) == "accepted"
                && role_of(row, event, &managers) == "Admin"
                && !text(row, "userId").is_empty()
        })
        .min_by_key(|row| (sortable_date(text(row, "actionAtIso")), text(row, "userId")))
        .map(|row| text(row, "userId"))
        .unwrap_or_default();
    if creator != uid {
        return Ok((String::new(), !creator.is_empty() || !successor.is_empty()));
    }
    Ok((successor.to_string(), !successor.is_empty()))
}

async fn transfer_event_ownership(
    db: &Database,
    id: &str,
    uid: &str,
    successor: &str,
    now: &str,
) -> mongodb::error::Result<()> {
    let events = db.collection::<Document>("events");
    let docs: Vec<_> = events
        .find(doc! {"sourceId":id})
        .await?
        .try_collect()
        .await?;
    let Some(canonical) = docs
        .iter()
        .find(|row| text(row, "ownerUserId") == uid && text(row, "creatorUserId") == uid)
        .or_else(|| docs.iter().max_by_key(|row| event_rank(row)))
    else {
        return Ok(());
    };
    let profile = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":successor})
        .projection(doc! {"name":1,"initials":1,"gender":1,"city":1})
        .await?
        .unwrap_or_default();
    let gender = if profile.is_empty() {
        ""
    } else if text(&profile, "gender") == "woman" {
        "woman"
    } else {
        "man"
    };
    let common = doc! {"creatorUserId":successor,"creatorName":first_non_blank([text(&profile,"name"),successor]),"creatorInitials":text(&profile,"initials"),"creatorGender":gender,"creatorCity":text(&profile,"city"),"updatedUser":uid,"updatedDate":now};
    let mut writes: Vec<WriteModel> = Vec::new();
    for row in &docs {
        if member_id(row) != member_id(canonical) && text(row, "ownerUserId") == successor {
            writes.push(
                DeleteOneModel::builder()
                    .namespace(events.namespace())
                    .filter(doc! {"_id":row.get("_id"),"sourceId":id,"ownerUserId":successor})
                    .build()
                    .into(),
            );
        }
    }
    for row in &docs {
        let mut patch = common.clone();
        if member_id(row) == member_id(canonical) {
            patch.insert("ownerUserId", successor);
        } else if text(row, "ownerUserId") == successor {
            continue;
        }
        let admins = profile_strings(row, "admins");
        patch.insert(
            "admins",
            distinct_ids(
                admins
                    .iter()
                    .map(String::as_str)
                    .filter(|v| *v != uid)
                    .chain([successor]),
            ),
        );
        writes.push(UpdateOneModel::builder().namespace(events.namespace()).filter(doc!{"_id":row.get("_id"),"sourceId":id,"creatorUserId":row.get("creatorUserId")}).update(doc!{"$set":patch}).build().into());
    }
    db.client().bulk_write(writes).await?;
    refresh_event_slots(db, id).await
}

fn owner_event<'a>(docs: &'a [Document], uid: &str) -> Option<&'a Document> {
    docs.iter()
        .filter(|row| text(row, "ownerUserId") == uid)
        .max_by_key(|row| event_rank(row))
}

async fn trash_participation(
    db: &Database,
    ids: &[String],
    root: &str,
    uid: &str,
    now: &str,
    repair: bool,
) -> mongodb::error::Result<bool> {
    let docs = participation_events(db, ids).await?;
    if repair
        && docs.get(root).into_iter().flatten().any(|row| {
            text(row, "ownerUserId") == uid
                && text(row, "status") == "T"
                && !text(row, "statusBeforeSuppression").is_empty()
        })
    {
        return Ok(false);
    }
    let events = db.collection::<Document>("events");
    let mut writes: Vec<WriteModel> = Vec::new();
    for id in ids {
        let Some(rows) = docs.get(id) else { continue };
        let own = owner_event(rows, uid);
        let Some(base) = own.or_else(|| rows.iter().max_by_key(|row| event_rank(row))) else {
            continue;
        };
        let mut patch = doc! {"status":"T","trashedAtIso":now,"updatedDate":now,"updatedUser":uid};
        if text(base, "status") != "T" {
            patch.insert("statusBeforeSuppression", base.get("status"));
        }
        if let Some(row) = own {
            writes.push(
                UpdateOneModel::builder()
                    .namespace(events.namespace())
                    .filter(doc! {"_id":row.get("_id"),"sourceId":id,"ownerUserId":uid})
                    .update(doc! {"$set":patch})
                    .build()
                    .into(),
            );
        } else {
            let mut next = base.clone();
            next.insert("_id", ObjectId::new());
            next.insert("syncKey", Uuid::new_v4().to_string());
            next.insert("ownerUserId", uid);
            next.extend(patch);
            writes.push(
                InsertOneModel::builder()
                    .namespace(events.namespace())
                    .document(next)
                    .build()
                    .into(),
            );
        }
    }
    if writes.is_empty() {
        return Ok(false);
    }
    db.client().bulk_write(writes).await?;
    Ok(true)
}

pub(super) fn group_counter_scope(id: &str) -> Option<(&str, &str)> {
    if let Some(i) = id.find(":mingle-round-").filter(|i| *i > 0)
        && let Some((sub, _)) = id[i + 1..].split_once(":table:")
    {
        return Some((&id[..i], sub));
    }
    let (parent, _) = id.split_once(":group:")?;
    parent
        .rsplit_once(':')
        .filter(|(root, sub)| !root.is_empty() && !sub.is_empty())
}

pub(super) async fn refresh_sub_event_members(
    db: &Database,
    id: &str,
) -> mongodb::error::Result<()> {
    let Some((owner, sub)) = id
        .rsplit_once(':')
        .filter(|(root, sub)| !root.is_empty() && !sub.is_empty())
    else {
        return Ok(());
    };
    let parent = super::activities_resources::authorization_event_id(owner, "");
    let snapshot = member_snapshot(db, "subEvent", id, false).await?;
    let result=db.collection::<Document>("events").update_many(doc!{"sourceId":parent,"subEvents.id":sub},doc!{"$set":{"subEvents.$[stage].membersAccepted":count(&snapshot,"acceptedMembers")as i32,"subEvents.$[stage].membersPending":count(&snapshot,"pendingMembers")as i32}}).array_filters(vec![doc!{"stage.id":sub}]).await?;
    if result.matched_count > 0 {
        refresh_event_slots(db, parent).await?;
    }
    Ok(())
}

async fn refresh_participation_tree(
    db: &Database,
    ids: &[String],
    uid: &str,
    tree: &[Document],
) -> mongodb::error::Result<()> {
    for id in ids {
        sync_participation(db, id, uid).await?;
        refresh_event_members(db, id, false).await?;
    }
    let mut subs = Vec::new();
    let mut groups = Vec::new();
    for row in tree {
        let owner = text(row, "ownerId");
        match text(row, "ownerType") {
            "subEvent" => subs.push(owner),
            "group" => {
                if let Some(pair) = group_counter_scope(owner)
                    && !groups.contains(&pair)
                {
                    groups.push(pair)
                }
            }
            _ => {}
        }
    }
    for sub in distinct_ids(subs) {
        refresh_sub_event_members(db, &sub).await?;
    }
    for (root, sub) in groups {
        sync_tournament_parent(db, root, sub).await?;
    }
    Ok(())
}

fn restorable(v: &str) -> bool {
    matches!(v, "accepted" | "pending" | "I" | "disqualified")
}

async fn write_participation_states(
    db: &Database,
    root: &str,
    uid: &str,
    now: &str,
    tree: &[Document],
    restore: bool,
) -> mongodb::error::Result<()> {
    let members = db.collection::<Document>("activityMembers");
    let mut writes = Vec::new();
    for row in tree {
        let mut filter = doc! {"_id":row.get("_id"),"userId":uid,"status":row.get("status")};
        let patch = if restore {
            filter.insert("suppressionRootOwnerId", row.get("suppressionRootOwnerId"));
            doc! {"status":restore_member_status(row),"statusBeforeSuppression":null,"suppressionRootOwnerId":null,"suppressedAtIso":null,"updatedDate":now,"updatedUser":uid}
        } else {
            doc! {"statusBeforeSuppression":status(row),"status":"suppressed","suppressionRootOwnerId":root,"suppressedAtIso":now,"updatedDate":now,"updatedUser":uid}
        };
        writes.push(
            UpdateOneModel::builder()
                .namespace(members.namespace())
                .filter(filter)
                .update(doc! {"$set":patch})
                .build(),
        );
    }
    if db.client().bulk_write(writes).await?.matched_count != tree.len() as i64 {
        return Err(mongodb::error::Error::custom(
            "event membership changed during participation update",
        ));
    }
    Ok(())
}

pub async fn suppress_event_participation(
    db: &Database,
    user: &Document,
    id: &str,
    outbox: &impl NotificationDelivery,
) -> Result<Option<EventRemoval>, StatusCode> {
    let uid = text(user, "userId");
    if uid.is_empty() || id.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let _guard = event_join_lock(id).lock().await;
    let mut event = member_event(db, id, true).await.map_err(|_| STORAGE)?;
    if event.is_empty() || text(&event, "workspaceGroupId") != text(user, "workspaceGroupId") {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut tree = participation_tree(db, id, uid).await.map_err(|_| STORAGE)?;
    let Some(current) = tree
        .iter()
        .find(|r| text(r, "ownerType") == "event" && text(r, "ownerId") == id)
        .cloned()
    else {
        return Ok(None);
    };
    let mut previous = status(&current);
    let repair = previous == "suppressed"
        && text(&current, "suppressionRootOwnerId") == id
        && restorable(text(&current, "statusBeforeSuppression"));
    if !repair && !matches!(previous, "accepted" | "pending" | "I") {
        return Ok(None);
    }
    let now = iso(OffsetDateTime::now_utc());
    let mut successor = String::new();
    if repair {
        previous = text(&current, "statusBeforeSuppression");
    } else {
        let (next, allowed) = leave_successor(db, &event, &current, uid)
            .await
            .map_err(|_| STORAGE)?;
        if !allowed {
            return Ok(None);
        }
        if !next.is_empty() {
            transfer_event_ownership(db, id, uid, &next, &now)
                .await
                .map_err(|_| STORAGE)?;
            successor = next;
            event = member_event(db, id, true).await.map_err(|_| STORAGE)?;
        }
    }
    tree.retain(|row| {
        if repair {
            status(row) == "suppressed" && text(row, "suppressionRootOwnerId") == id
        } else {
            restorable(status(row))
        }
    });
    let sources = distinct_ids(
        tree.iter()
            .filter(|row| text(row, "ownerType") == "event")
            .map(|row| text(row, "ownerId")),
    );
    let saved = trash_participation(db, &sources, id, uid, &now, repair)
        .await
        .map_err(|_| STORAGE)?;
    if !repair {
        write_participation_states(db, id, uid, &now, &tree, false)
            .await
            .map_err(|_| STORAGE)?;
    }
    let pending = previous != "accepted";
    let announce = !repair && !pending;
    let change = EventMemberStatus {
        event,
        at: now,
        action: "left",
        description: "left",
        name: String::new(),
        accepted: Vec::new(),
        rooms: Vec::new(),
    };
    let mut result = EventRemoval {
        change,
        pending,
        announce,
        promoted: Vec::new(),
        chat_users: Vec::new(),
        tournament: Vec::new(),
        assets: HashMap::new(),
        repair,
        applied: !repair || saved,
        successor,
        sources,
    };
    if repair {
        refresh_participation_tree(db, &result.sources, uid, &tree)
            .await
            .map_err(|_| STORAGE)?;
    }
    if !pending {
        result.assets = crate::domain::assets::service::asset_member_cleanup::remove_event_members(
            db,
            id,
            &[uid.to_owned()],
            user,
            &result.change.at,
            outbox,
        )
        .await
        .map_err(|_| STORAGE)?;
        result.promoted = refresh_with_waitlist(db, &result.change.event, true, outbox)
            .await?
            .promoted;
        if announce {
            result.change.name = member_display_name(db, uid).await?;
            removal_audience(db, id, &mut result)
                .await
                .map_err(|_| STORAGE)?;
            notify_event_member_status(outbox, &result.change, uid, uid).await?;
        }
    }
    if !repair {
        refresh_participation_tree(db, &result.sources, uid, &tree)
            .await
            .map_err(|_| STORAGE)?;
        if pending && invitation(&current) {
            Inbox {
                db: db.clone(),
                recipient: first_non_blank([text(user, "accountUserId"), uid])
                    .unwrap_or(uid)
                    .to_string(),
                community: false,
                account: false.into(),
            }
            .mark_event_invitation_resolved(id)
            .await?;
        } else if previous == "pending" && text(&current, "requestKind") != "payment" {
            let event = &result.change.event;
            let mut admins = profile_strings(event, "admins");
            admins.insert(0, text(event, "creatorUserId").into());
            notify_join_request_changed(outbox, event, user, &admins, &result.change.at, true)
                .await?;
        }
    }
    Ok(Some(result))
}

use super::{
    event_cancellation::EventAction,
    event_join::join_at_capacity,
    event_member_actions::{EventApproval, joined_audience},
};

fn canonical_participation_event(docs: &[Document]) -> Option<&Document> {
    docs.iter()
        .filter(|row| {
            let owner = text(row, "ownerUserId");
            !owner.is_empty() && owner == text(row, "creatorUserId")
        })
        .max_by_key(|row| event_rank(row))
}

fn restore_member_status(row: &Document) -> &str {
    if status(row) == "deleted" {
        "accepted"
    } else {
        text(row, "statusBeforeSuppression")
    }
}
fn restorable_member(row: &Document, id: &str) -> bool {
    status(row) == "suppressed"
        && text(row, "suppressionRootOwnerId") == id
        && restorable(text(row, "statusBeforeSuppression"))
}
pub(super) fn restore_event_status(s: &str) -> &str {
    match s {
        "" | "T" | "UR" | "B" | "D" | "I" => "A",
        _ => s,
    }
}

impl EventAction {
    // Validate every accepted event and slot before changing the first membership.
    pub async fn restore_participation(
        &self,
        db: &Database,
    ) -> Result<(bool, Option<EventApproval>), StatusCode> {
        let (id, uid) = (self.id.as_str(), self.actor.as_str());
        let _guard = event_join_lock(id).lock().await;
        let tree = participation_tree(db, id, uid).await.map_err(|_| STORAGE)?;
        let is_root =
            |row: &Document| text(row, "ownerType") == "event" && text(row, "ownerId") == id;
        let Some(root) = tree.iter().find(|row| is_root(row)) else {
            return Ok((false, None));
        };
        let ids = distinct_ids(
            tree.iter()
                .filter(|row| {
                    is_root(row)
                        || text(row, "ownerType") == "event"
                            && text(row, "suppressionRootOwnerId") == id
                })
                .map(|row| text(row, "ownerId")),
        );
        let docs = participation_events(db, &ids).await.map_err(|_| STORAGE)?;
        let workspace = self.event.get_str("workspaceGroupId").ok();
        let Some(roots) = docs.get(id) else {
            return Ok((false, None));
        };
        let Some(canonical) = canonical_participation_event(roots).filter(|e| {
            text(e, "status") != "T" && e.get_str("workspaceGroupId").ok() == workspace
        }) else {
            return Ok((false, None));
        };
        let overlay = roots
            .iter()
            .any(|d| text(d, "ownerUserId") == uid && text(d, "status") == "T");
        // Older records lack a suppression marker. An organizer deletion is never a self-leave.
        let legacy = overlay
            && status(root) == "deleted"
            && text(root, "suppressionRootOwnerId").is_empty()
            && text(root, "updatedUser") == uid;
        let invite =
            overlay && (status(root) == "I" || status(root) == "pending" && invitation(root));
        if !legacy && !invite && !restorable_member(root, id) {
            return Ok((false, None));
        }
        let mut restored = Vec::new();
        let mut affected = Vec::new();
        let mut root_members = None;
        for row in &tree {
            if !(restorable_member(row, id) || is_root(row) && legacy) {
                continue;
            }
            restored.push(row.clone());
            if text(row, "ownerType") != "event" {
                continue;
            }
            let owner = text(row, "ownerId");
            let Some(list) = docs.get(owner) else {
                continue;
            };
            affected.push(owner);
            if restore_member_status(row) != "accepted" {
                continue;
            }
            let Some(event) = canonical_participation_event(list).filter(|e| {
                text(e, "status") != "T" && e.get_str("workspaceGroupId").ok() == workspace
            }) else {
                return Ok((false, None));
            };
            let rows:Vec<Document>=db.collection::<Document>("activityMembers").find(doc!{"ownerType":"event","ownerId":owner}).projection(doc!{"userId":1,"status":1,"role":1,"organizerOnly":1,"pendingSource":1,"requestKind":1}).await.map_err(|_|STORAGE)?.try_collect().await.map_err(|_|STORAGE)?;
            if join_at_capacity(event, &rows, uid) {
                return Ok((false, None));
            }
            if is_root(row) {
                root_members = Some(rows)
            }
        }
        let now = iso(OffsetDateTime::now_utc());
        let events = db.collection::<Document>("events");
        let mut writes = Vec::new();
        for (owner, list) in &docs {
            if canonical_participation_event(list).is_none_or(|e| text(e, "status") == "T") {
                continue;
            }
            for row in list {
                let before = text(row, "statusBeforeSuppression");
                if text(row, "ownerUserId") != uid
                    || text(row, "status") != "T"
                    || (!invite && before.is_empty())
                {
                    continue;
                }
                let filter = doc! {"_id":row.get("_id"),"ownerUserId":uid,"status":"T"};
                let fields = doc! {"status":restore_event_status(before),"statusBeforeSuppression":null,"trashedAtIso":null,"updatedDate":&now,"updatedUser":uid};
                writes.push(
                    UpdateOneModel::builder()
                        .namespace(events.namespace())
                        .filter(filter)
                        .update(doc! {"$set":fields})
                        .build(),
                );
                affected.push(owner.as_str());
            }
        }
        if writes.is_empty() && restored.is_empty() {
            return Ok((false, None));
        }
        let n = writes.len();
        if n > 0
            && db
                .client()
                .bulk_write(writes)
                .await
                .map_err(|_| STORAGE)?
                .matched_count
                != n as i64
        {
            return Err(STORAGE);
        }
        if !restored.is_empty() {
            write_participation_states(db, id, uid, &now, &restored, true)
                .await
                .map_err(|_| STORAGE)?
        }
        refresh_participation_tree(db, &distinct_ids(affected), uid, &restored)
            .await
            .map_err(|_| STORAGE)?;
        let Some(mut rows) = root_members else {
            return Ok((true, None));
        };
        for row in &mut rows {
            if text(row, "userId") == uid {
                row.insert("status", "accepted");
            }
        }
        let mut approval = EventApproval {
            event: canonical.clone(),
            at: now,
            ..Default::default()
        };
        joined_audience(db, &mut approval, &rows, uid, false).await?;
        Ok((true, Some(approval)))
    }
}

impl EventAction {
    // Only a cancelled draft with all refunds complete can discard its old participation.
    pub async fn retire_cancelled_participation(
        &self,
        db: &Database,
        user: &Document,
        outbox: &impl NotificationDelivery,
    ) -> Result<(), StatusCode> {
        use crate::domain::{
            accounts::service::user_activity_counters::refresh_event_counters,
            affinity::service::affinity_recompute_task::event_members_changed,
            assets::service::asset_member_cleanup::remove_event_members,
            payments::service::event_checkout_basket::retire_cancelled_reservations,
        };
        let id = self.id.as_str();
        let _guard = event_join_lock(id).lock().await;
        let members = db.collection::<Document>("activityMembers");
        let roots: Vec<Document> = members
            .find(doc! {"ownerType":"event","ownerId":id,"role":{"$ne":"Admin"}})
            .projection(doc! {"userId":1})
            .await
            .map_err(|_| STORAGE)?
            .try_collect()
            .await
            .map_err(|_| STORAGE)?;
        let users = distinct_ids(roots.iter().map(|row| text(row, "userId")));
        if users.is_empty() {
            return Ok(());
        }
        let tree = participant_trees(db, id, &users)
            .await
            .map_err(|_| STORAGE)?;
        let ids = distinct_ids(
            std::iter::once(id).chain(
                tree.iter()
                    .filter(|row| text(row, "ownerType") == "event")
                    .map(|row| text(row, "ownerId")),
            ),
        );
        let keys = tree
            .iter()
            .filter_map(|row| row.get("_id").cloned())
            .collect::<Vec<_>>();
        let now = iso(OffsetDateTime::now_utc());
        let mut fields = super::event_member_actions::deleted_member_fields(&self.actor, &now);
        fields.insert("status", "removed");
        members
            .update_many(
                doc! {"_id":{"$in":keys},"userId":{"$in":&users}},
                doc! {"$set":fields},
            )
            .await
            .map_err(|_| STORAGE)?;
        // Keep the roots addressable so a retry can finish an interrupted cleanup.
        remove_event_members(db, id, &users, user, &now, outbox)
            .await
            .map_err(|_| STORAGE)?;
        refresh_participation_tree(db, &ids, "", &tree)
            .await
            .map_err(|_| STORAGE)?;
        for source in ids {
            retire_cancelled_reservations(db, &source, &users)
                .await
                .map_err(|_| STORAGE)?;
            super::event_participation_ticket::reconcile_participation(db, &source, None)
                .await
                .map_err(|_| STORAGE)?;
        }
        refresh_event_counters(db, &users)
            .await
            .map_err(|_| STORAGE)?;
        event_members_changed(db, id, &self.actor)
            .await
            .map_err(|_| STORAGE)?;
        Ok(())
    }
}
