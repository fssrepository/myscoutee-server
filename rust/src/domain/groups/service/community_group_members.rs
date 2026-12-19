use super::{
    community_group_admission::{change_pending, new_member, notify_members, visible_group},
    community_group_reads::read,
};
use crate::domain::{
    events::service::community_membership::register,
    groups::mapper::community_group_mapper::{self as mapper, bucket, text},
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::domain::notifications::NotificationDelivery;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub(super) async fn active_members(db: &Database, id: &str) -> Result<Vec<Document>, StatusCode> {
    db.collection::<Document>("activityMembers")
        .find(doc! {"ownerType":"community","ownerId":id,"status":{"$in":["pending","accepted"]}})
        .await
        .map_err(|_| STORAGE)?
        .try_collect()
        .await
        .map_err(|_| STORAGE)
}

pub async fn roster(
    db: &Database,
    actor: &Document,
    id: &str,
    pending_only: bool,
) -> Result<Vec<Value>, StatusCode> {
    let uid = text(actor, "userId");
    let (g, own) = visible_group(db, id, uid).await?;
    let admin = own.as_ref().is_some_and(|m| bucket(m) == "hosting");
    let hide = g.get_bool("hideMembers") == Ok(true);
    let visible = active_members(db, id)
        .await?
        .into_iter()
        .filter(|m| {
            if pending_only && text(m, "status") != "pending" {
                return false;
            }
            admin
                || text(m, "userId") == uid
                || text(m, "status") == "accepted" && (!hide || text(m, "role") == "Admin")
        })
        .collect::<Vec<_>>();
    if visible.is_empty() {
        return Ok(vec![]);
    }
    let ids = visible
        .iter()
        .map(|m| text(m, "userId"))
        .collect::<Vec<_>>();
    let mut rows = db
        .collection::<Document>("users")
        .find(doc! {"userId":{"$in":ids}})
        .projection(
            doc! {"userId":1,"name":1,"initials":1,"gender":1,"city":1,"images":{"$slice":1}},
        )
        .await
        .map_err(|_| STORAGE)?;
    let mut users = HashMap::new();
    while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
        users.insert(text(&row, "userId").to_string(), row);
    }
    Ok(visible
        .iter()
        .filter_map(|m| {
            users
                .get(text(m, "userId"))
                .map(|user| mapper::member(m, user, uid))
        })
        .collect())
}

pub async fn summary(db: &Database, actor: &Document, id: &str) -> Result<Value, StatusCode> {
    let detail = read(db, actor, Default::default(), Some(id), false).await?;
    let rows = roster(db, actor, id, false).await?;
    let mut accepted = vec![];
    let mut pending = vec![];
    for m in &rows {
        if m["status"] == "accepted" {
            accepted.push(&m["userId"])
        } else {
            pending.push(&m["userId"])
        }
    }
    Ok(
        json!({"ownerType":"community","ownerId":id,"acceptedMembers":detail["acceptedMembers"],"pendingMembers":detail["pendingMembers"],"capacityTotal":detail["acceptedMembers"],"acceptedMemberUserIds":accepted,"pendingMemberUserIds":pending}),
    )
}

pub async fn invite(
    db: &Database,
    actor: &Document,
    id: &str,
    ids: &[String],
    outbox: &impl NotificationDelivery,
) -> Result<Value, StatusCode> {
    let uid = text(actor, "userId");
    let (g, own) = visible_group(db, id, uid).await?;
    if !own.as_ref().is_some_and(|m| bucket(m) == "hosting")
        || text(&g, "lifecycleStatus") == "under-review"
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if ids.len() > 200 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut people = db
        .collection::<Document>("users")
        .find(doc! {"userId":{"$in":ids.to_vec()},"workspaceGroupId":null})
        .projection(doc! {"userId":1})
        .await
        .map_err(|_| STORAGE)?;
    let mut candidates = HashSet::new();
    while let Some(u) = people.try_next().await.map_err(|_| STORAGE)? {
        candidates.insert(text(&u, "userId").to_string());
    }
    let mut previous = db
        .collection::<Document>("activityMembers")
        .find(doc! {"ownerType":"community","ownerId":id,"userId":{"$in":ids.to_vec()}})
        .await
        .map_err(|_| STORAGE)?;
    let mut by_user = HashMap::new();
    while let Some(m) = previous.try_next().await.map_err(|_| STORAGE)? {
        let user = text(&m, "userId");
        if matches!(text(&m, "status"), "accepted" | "pending") {
            candidates.remove(user);
        }
        by_user.insert(user.to_owned(), m);
    }
    let mut invited = vec![];
    for user in ids {
        if !candidates.remove(user) {
            continue;
        }
        register(
            db,
            new_member(&g, user, "Member", "pending", "invite", uid),
            by_user.get(user),
        )
        .await?;
        invited.push(user);
    }
    if !invited.is_empty() {
        change_pending(db, id, invited.len() as i32).await?;
    }
    for member in active_members(db, id).await? {
        let user = text(&member, "userId");
        if bucket(&member) == "invitations"
            && text(&member, "invitedByUserId") == uid
            && ids.iter().any(|id| id == user)
        {
            notify_members(
                outbox,
                &g,
                "invite",
                uid,
                &member,
                vec![user.to_owned()],
                false,
            )
            .await?;
        }
    }
    let rows = roster(db, actor, id, false).await?;
    let detail = read(db, actor, Default::default(), Some(id), false).await?;
    Ok(json!({"members":rows,"invitedUserIds":invited,"rejections":[],"group":detail}))
}

pub async fn require_admin(db: &Database, actor: &Document, id: &str) -> Result<(), StatusCode> {
    use super::{
        community_group_actions::{action_group, admin},
        community_group_admission::find_member,
    };
    let group = action_group(db, id).await?;
    let own = find_member(db, id, text(actor, "userId")).await?;
    if matches!(text(&group, "lifecycleStatus"), "deleted" | "under-review")
        || !own.as_ref().is_some_and(admin)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}
