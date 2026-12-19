use super::{
    community_group_admission::{change_pending, find_member, notify_members},
    community_group_members::{active_members, roster},
    community_group_reads::{counters, profiles},
};
use crate::domain::{
    accounts::repository::community_group_profiles::admit,
    community::service::community_case_counter_work::group_admins_changed,
    events::service::community_membership::transition,
    groups::{
        api::base_groups::BASE_IDS,
        mapper::community_group_mapper::{self as mapper, bucket, text},
    },
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{
    common::iso,
    domain::{accounts::profile_strings, notifications::NotificationDelivery},
};
use serde_json::{Value, json};
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const DENIED: StatusCode = StatusCode::FORBIDDEN;

pub(super) fn admin(m: &Document) -> bool {
    bucket(m) == "hosting"
}
fn member_ids(rows: &[Document], include: impl Fn(&Document) -> bool) -> Vec<String> {
    rows.iter()
        .filter(|m| include(m))
        .map(|m| text(m, "userId").to_owned())
        .collect()
}
pub(super) async fn action_group(db: &Database, id: &str) -> Result<Document, StatusCode> {
    db.collection::<Document>("communityGroups")
        .find_one(doc! {"_id":id})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)
}
async fn claim(db: &Database, g: &Document, user: &str, expected: &str) -> Result<(), StatusCode> {
    let result=db.collection::<Document>("communityGroups").update_one(doc!{"_id":g.get("_id"),"lifecycleStatus":expected,"ownerReleasedAtIso":g.get("ownerReleasedAtIso")},doc!{"$set":{"ownerUserId":user,"lifecycleStatus":"active","updatedAtIso":iso(OffsetDateTime::now_utc())},"$inc":{"version":1_i64}}).await.map_err(|_|STORAGE)?;
    if result.matched_count == 0 {
        return Err(StatusCode::CONFLICT);
    }
    Ok(())
}

async fn apply_action(
    db: &Database,
    g: &Document,
    own: &Document,
    target: &mut Document,
    actor: &str,
    action: &str,
) -> Result<(), StatusCode> {
    let id = text(g, "_id");
    let uid = text(target, "userId").to_owned();
    let is_self = actor == uid;
    let owner = text(g, "ownerUserId") == uid;
    let state = text(g, "lifecycleStatus");
    let restore = action == "restore"
        && is_self
        && text(target, "status") == "deleted"
        && text(target, "role") == "Admin"
        && bucket(target) == "trash"
        && state == "deleted";
    if state == "deleted" && !restore || action != "restore" && !mapper::visible(g, own) {
        return Err(StatusCode::NOT_FOUND);
    }
    let awaiting = state == "under-review";
    if awaiting && !matches!(action, "take-over" | "remove" | "restore") {
        return Err(StatusCode::CONFLICT);
    }
    match action {
        "restore" => {
            if !is_self || bucket(target) != "trash" {
                return Err(DENIED);
            }
            if restore {
                claim(db, g, actor, "deleted").await?;
            }
            target.insert("role", if restore { "Admin" } else { "Member" });
            target.insert("organizerOnly", false);
            target.insert("managerGrantedByUserId", Bson::Null);
            if text(target, "status") == "blocked" {
                target.insert("status", "pending");
                target.insert("requestKind", "join");
                target.insert("pendingSource", "member");
            } else {
                target.insert("status", "accepted");
            }
        }
        "accept" => {
            let invite = text(target, "requestKind") == "invite";
            if text(target, "status") != "pending"
                || invite && !is_self
                || !invite && (!admin(own) || is_self)
            {
                return Err(DENIED);
            }
            if g.get_document("policy")
                .and_then(|p| p.get_bool("workspace"))
                == Ok(true)
            {
                let user = db
                    .collection::<Document>("users")
                    .find_one(doc! {"userId":&uid})
                    .await
                    .map_err(|_| STORAGE)?
                    .ok_or(StatusCode::NOT_FOUND)?;
                admit(db, g, &user).await.map_err(|_| STORAGE)?;
            }
            target.insert("status", "accepted");
            target.insert("requestKind", Bson::Null);
            target.insert("pendingSource", Bson::Null);
        }
        "remove" => {
            if !matches!(text(target, "status"), "accepted" | "pending")
                || !is_self && (!admin(own) || owner || admin(target))
            {
                return Err(DENIED);
            }
            target.insert("status", if is_self { "deleted" } else { "blocked" });
            target.insert("managerGrantedByUserId", Bson::Null);
        }
        "grant-vote" | "revoke-vote" => {
            if !admin(own) || text(target, "status") != "accepted" {
                return Err(DENIED);
            }
            target.insert("votingEligible", action == "grant-vote");
        }
        "promote-admin" => {
            if !admin(own) || is_self || text(target, "status") != "accepted" || admin(target) {
                return Err(DENIED);
            }
            target.insert("role", "Admin");
            target.insert("managerGrantedByUserId", actor);
        }
        "step-down-admin" | "revoke-admin" => {
            if !admin(target)
                || action == "step-down-admin" && !is_self
                || action == "revoke-admin"
                    && (!admin(own)
                        || is_self
                        || owner
                        || text(target, "managerGrantedByUserId") != actor)
            {
                return Err(DENIED);
            }
            target.insert("role", "Member");
            target.insert("organizerOnly", false);
            target.insert("managerGrantedByUserId", Bson::Null);
        }
        "take-over" => {
            if !is_self || !awaiting || text(target, "status") != "accepted" {
                return Err(DENIED);
            }
            if !admin(target) && active_members(db, id).await?.iter().any(admin) {
                return Err(DENIED);
            }
            claim(db, g, actor, "under-review").await?;
            target.insert("role", "Admin");
            target.insert("managerGrantedByUserId", Bson::Null);
        }
        "set-organizer-only" | "set-participant" => {
            if !is_self || !admin(target) {
                return Err(DENIED);
            }
            target.insert("organizerOnly", action == "set-organizer-only");
        }
        _ => return Err(StatusCode::BAD_REQUEST),
    }
    for flag in ["organizerOnly", "votingEligible"] {
        target.insert(flag, target.get_bool(flag).unwrap_or_default());
    }
    let now = iso(OffsetDateTime::now_utc());
    target.insert("updatedDate", &now);
    target.insert("actionAtIso", now);
    target.insert("communityActor", actor);
    target.insert("communityAction", action);
    Ok(())
}

async fn update_group(
    db: &Database,
    g: &Document,
    previous: &Document,
    target: &Document,
    actor: &str,
    action: &str,
    remaining: &[Document],
) -> Result<(), StatusCode> {
    let (id, now) = (text(g, "_id"), text(target, "actionAtIso"));
    let groups = db.collection::<Document>("communityGroups");
    let delta = i32::from(text(target, "status") == "pending")
        - i32::from(text(previous, "status") == "pending");
    if delta != 0 {
        change_pending(db, id, delta).await?;
    } else {
        groups
            .update_one(
                doc! {"_id":id},
                doc! {"$max":{"updatedAtIso":now},"$inc":{"version":1_i64}},
            )
            .await
            .map_err(|_| STORAGE)?;
    }
    let mut candidates = vec![];
    let mut state = "deleted";
    if !remaining.is_empty() {
        let released = text(g, "ownerUserId") == text(target, "userId")
            && matches!(action, "remove" | "step-down-admin");
        if text(g, "lifecycleStatus") == "under-review" || !released && remaining.iter().any(admin)
        {
            return Ok(());
        }
        state = "under-review";
        candidates = member_ids(remaining, |m| text(m, "userId") != actor && admin(m));
        if candidates.is_empty() {
            candidates = member_ids(remaining, |m| {
                text(m, "userId") != actor && text(m, "status") == "accepted"
            });
        }
    }
    groups.update_one(doc!{"_id":id,"lifecycleStatus":{"$ne":"deleted"}},doc!{"$set":{"lifecycleStatus":state,"ownerReleasedAtIso":now,"updatedAtIso":now,"takeoverCandidates":candidates},"$inc":{"version":1_i64}}).await.map_err(|_|STORAGE)?;
    Ok(())
}

async fn notify_transition(
    outbox: &impl NotificationDelivery,
    g: &Document,
    target: &Document,
    actor: &str,
    action: &str,
    remaining: &[Document],
) -> Result<(), StatusCode> {
    let uid = text(target, "userId");
    let released =
        text(g, "ownerUserId") == uid && g.get("ownerReleasedAtIso") == target.get("actionAtIso");
    if released && text(g, "lifecycleStatus") == "under-review" || action == "take-over" {
        let kind = if action == "take-over" {
            "takeover"
        } else {
            "owner-left"
        };
        notify_members(
            outbox,
            g,
            kind,
            actor,
            target,
            profile_strings(g, "takeoverCandidates"),
            true,
        )
        .await?;
    }
    let (kind, ids, attention) = match action {
        "restore" if text(target, "status") == "pending" => {
            ("join-requested", member_ids(remaining, admin), false)
        }
        "accept" | "restore" => {
            let hide = g.get_bool("hideMembers") == Ok(true);
            (
                "member-joined",
                member_ids(remaining, |m| {
                    text(m, "status") == "accepted"
                        && (!hide || admin(m) || text(m, "userId") == uid)
                }),
                true,
            )
        }
        "remove" if !released => {
            let mut ids = vec![uid.to_owned()];
            ids.extend(member_ids(remaining, admin));
            ("member-removed", ids, true)
        }
        "promote-admin" | "revoke-admin" | "step-down-admin" => {
            ("role-changed", vec![uid.to_owned()], true)
        }
        _ => return Ok(()),
    };
    notify_members(outbox, g, kind, actor, target, ids, attention).await
}

async fn action_result(
    db: &Database,
    actor: &Document,
    g: &Document,
    target: &Document,
    remaining: &[Document],
) -> Result<Value, StatusCode> {
    let (id, uid) = (text(g, "_id"), text(actor, "userId"));
    let rows = if text(g, "lifecycleStatus") == "deleted"
        || text(target, "userId") == uid && text(target, "status") == "deleted"
    {
        vec![]
    } else {
        roster(db, actor, id, false).await?
    };
    let users = db.collection::<Document>("users");
    let owner = users
        .find_one(doc! {"userId":g.get("ownerUserId")})
        .projection(doc! {"name":1,"images":1,"locationCoordinates":1})
        .await
        .map_err(|_| STORAGE)?;
    if owner.is_none() && !BASE_IDS.contains(&id) {
        return Err(StatusCode::NOT_FOUND);
    }
    let current = users
        .find_one(doc! {"userId":uid})
        .projection(doc! {"menuCounters":1})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(STORAGE)?;
    let own = find_member(db, id, uid).await?.unwrap_or_default();
    let spaces = profiles(db, uid, &[id]).await.map_err(|_| STORAGE)?;
    let count = mapper::Members {
        accepted: remaining
            .iter()
            .filter(|m| text(m, "status") == "accepted")
            .count() as i64,
        has_admin: remaining.iter().any(admin),
    };
    let group = mapper::group(
        g,
        owner.as_ref(),
        actor,
        &own,
        spaces.get(id).unwrap_or(&Document::new()),
        &count,
        counters(&current, true),
    );
    Ok(json!({"members":rows,"counterOverrides":null,"group":group}))
}

pub async fn member_action(
    db: &Database,
    actor: &Document,
    id: &str,
    user: &str,
    action: &str,
    outbox: &impl NotificationDelivery,
) -> Result<Value, StatusCode> {
    let uid = text(actor, "userId");
    let g = action_group(db, id).await?;
    let previous = find_member(db, id, user)
        .await?
        .ok_or(StatusCode::NOT_FOUND)?;
    let own = find_member(db, id, uid).await?.unwrap_or_default();
    let replay = previous.get_str("communityAction") == Ok(action)
        && text(&previous, "communityActor") == uid
        && (admin(&own) || uid == user && !matches!(action, "grant-vote" | "revoke-vote"));
    let mut target = previous.clone();
    if !replay {
        apply_action(db, &g, &own, &mut target, uid, action).await?;
        transition(db, &mut target, &previous).await?;
    }
    let remaining = active_members(db, id).await?;
    if !replay {
        update_group(db, &g, &previous, &target, uid, action, &remaining).await?;
    }
    let g = action_group(db, id).await?;
    if text(&g, "groupType") == "community" {
        group_admins_changed(db, id).await.map_err(|_| STORAGE)?;
    }
    if !replay && matches!(text(&target, "status"), "deleted" | "blocked") {
        db.collection::<Document>("users")
            .update_one(
                doc! {"userId":user,"activeWorkspaceGroupId":id},
                doc! {"$unset":{"activeWorkspaceGroupId":""}},
            )
            .await
            .map_err(|_| STORAGE)?;
    }
    notify_transition(outbox, &g, &target, uid, action, &remaining).await?;
    action_result(db, actor, &g, &target, &remaining).await
}
