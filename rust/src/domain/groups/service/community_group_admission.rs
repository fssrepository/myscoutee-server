use super::community_group_reads::{actor, memberships, profiles, read};
use crate::domain::{
    accounts::repository::community_group_profiles::admit,
    events::service::community_membership::register,
    groups::{
        api::base_groups::BASE_IDS,
        dto::community_group_dtos::Request,
        mapper::community_group_mapper::{self as mapper, text},
    },
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::{distinct_ids, iso},
    domain::notifications::{NotificationDelivery, NotificationIntent},
};
use serde_json::Value;
use std::collections::BTreeMap;
use time::OffsetDateTime;

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub(super) fn new_member(
    group: &Document,
    user: &str,
    role: &str,
    status: &str,
    request: &str,
    inviter: &str,
) -> Document {
    let now = iso(OffsetDateTime::now_utc());
    let id = text(group, "_id");
    let mut m = doc! {"_id":format!("community:{id}:{user}"),"ownerType":"community","ownerId":id,"userId":user,
    "role":role,"status":status,"metWhere":group.get("name"),"metAtIso":&now,"actionAtIso":&now,"updatedDate":&now,"createdDate":&now,
    "organizerOnly":false,"votingEligible":false};
    if !request.is_empty() {
        m.insert("requestKind", request);
        m.insert(
            "pendingSource",
            if request == "invite" {
                "admin"
            } else {
                "member"
            },
        );
    }
    if !inviter.is_empty() {
        m.insert("invitedByUserId", inviter);
    }
    m
}

pub(super) async fn find_member(
    db: &Database,
    id: &str,
    user: &str,
) -> Result<Option<Document>, StatusCode> {
    db.collection::<Document>("activityMembers")
        .find_one(doc! {"ownerType":"community","ownerId":id,"userId":user})
        .await
        .map_err(|_| STORAGE)
}

pub async fn workspaces(db: &Database, profile: &Document) -> Result<Vec<Value>, StatusCode> {
    let account = actor(db, profile).await?;
    let uid = text(&account, "userId");
    let mut own = memberships(db, uid, None).await.map_err(|_| STORAGE)?;
    let mut ids = own
        .iter()
        .filter(|(_, m)| matches!(text(m, "status"), "accepted" | "pending"))
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    if text(&account, "hostTier").eq_ignore_ascii_case("Admin") {
        ids.extend(BASE_IDS.iter().map(|id| id.to_string()));
    }
    let groups: Vec<Document> = db
        .collection::<Document>("communityGroups")
        .find(doc! {"_id":{"$in":ids.clone()},"lifecycleStatus":{"$ne":"deleted"}})
        .sort(doc! {"name":1,"_id":1})
        .await
        .map_err(|_| STORAGE)?
        .try_collect()
        .await
        .map_err(|_| STORAGE)?;
    for g in &groups {
        let id = text(g, "_id");
        if own.contains_key(id) || !BASE_IDS.contains(&id) {
            continue;
        }
        // Only an absent base membership can be created automatically.
        if find_member(db, id, uid).await?.is_some() {
            continue;
        }
        match register(db, new_member(g, uid, "Admin", "accepted", "", ""), None).await {
            Ok(m) => {
                admit(db, g, &account).await.map_err(|_| STORAGE)?;
                own.insert(id.to_owned(), m);
            }
            Err(StatusCode::CONFLICT) => {
                if let Some(m) = find_member(db, id, uid).await? {
                    own.insert(id.to_owned(), m);
                }
            }
            Err(err) => return Err(err),
        }
    }
    let spaces = profiles(db, uid, &ids.iter().map(String::as_str).collect::<Vec<_>>())
        .await
        .map_err(|_| STORAGE)?;
    let empty = Document::new();
    Ok(groups
        .iter()
        .filter_map(|g| {
            let id = text(g, "_id");
            let m = own.get(id)?;
            matches!(text(m, "status"), "accepted" | "pending")
                .then(|| mapper::workspace(g, m, spaces.get(id).unwrap_or(&empty)))
        })
        .collect())
}

pub(super) async fn change_pending(db: &Database, id: &str, delta: i32) -> Result<(), StatusCode> {
    db.collection::<Document>("communityGroups").update_one(doc!{"_id":id},doc!{"$inc":{"pendingMembers":delta,"version":1i64},"$set":{"updatedAtIso":iso(OffsetDateTime::now_utc())}}).await.map_err(|_|STORAGE)?;
    Ok(())
}

pub(super) async fn notify_members(
    outbox: &impl NotificationDelivery,
    g: &Document,
    action: &str,
    actor: &str,
    m: &Document,
    recipients: Vec<String>,
    attention: bool,
) -> Result<(), StatusCode> {
    let recipients = distinct_ids(
        recipients
            .iter()
            .map(String::as_str)
            .filter(|s| *s != actor),
    );
    if recipients.is_empty() {
        return Ok(());
    }
    let id = text(g, "_id");
    let name = text(g, "name");
    let kind = format!("community-{action}");
    let mut payload = BTreeMap::from([
        ("workspaceGroupId".into(), id.to_owned()),
        ("workspaceGroupName".into(), name.to_owned()),
        ("communityGroupId".into(), id.to_owned()),
        ("senderUserId".into(), actor.to_owned()),
        ("memberUserId".into(), text(m, "userId").to_owned()),
        (
            "notification_message_key".into(),
            format!("notification.kind.{kind}.message"),
        ),
    ]);
    if attention {
        payload.insert("communityAttention".into(), "members".into());
    }
    let operation = format!("{kind}:{}:{}", text(m, "_id"), text(m, "actionAtIso"));
    const QUERY: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'*');
    let encoded = percent_encoding::utf8_percent_encode(id, QUERY)
        .to_string()
        .replace("%20", "+");
    let click_url = format!("/game?communityGroupId={encoded}");
    let intent = NotificationIntent {
        r#type: kind.clone(),
        entity_type: "community".into(),
        entity_id: id.into(),
        recipient_scope: "members".into(),
        recipient_user_ids: recipients,
        title: name.into(),
        body: name.into(),
        click_url,
        icon_url: text(g, "imageUrl").into(),
        badge_url: "/assets/logo/heart.webp".into(),
        tag: format!("{kind}:{id}"),
        payload,
        created_user: actor.into(),
    };
    outbox
        .enqueue_once(&operation, &intent)
        .await
        .map_err(|_| STORAGE)?;
    Ok(())
}

pub async fn visible_group(
    db: &Database,
    id: &str,
    uid: &str,
) -> Result<(Document, Option<Document>), StatusCode> {
    let g = db
        .collection::<Document>("communityGroups")
        .find_one(doc! {"_id":id})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let old = find_member(db, id, uid).await?;
    let empty = Document::new();
    let m = old.as_ref().unwrap_or(&empty);
    if !mapper::visible(&g, m) {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok((g, old))
}

pub async fn join(
    db: &Database,
    profile: &Document,
    id: &str,
    outbox: &impl NotificationDelivery,
) -> Result<Value, StatusCode> {
    let account = actor(db, profile).await?;
    let uid = text(&account, "userId");
    let (g, old) = visible_group(db, id, uid).await?;
    let empty = Document::new();
    let m = old.as_ref().unwrap_or(&empty);
    if text(&g, "lifecycleStatus") == "under-review"
        || g.get_str("moderationStatus").is_ok_and(|s| s != "accepted")
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if BASE_IDS.contains(&id) {
        if text(m, "status") == "blocked" {
            return Err(StatusCode::FORBIDDEN);
        }
        if text(m, "status") != "accepted" {
            register(
                db,
                new_member(&g, uid, "Member", "accepted", "", ""),
                old.as_ref(),
            )
            .await?;
            if text(m, "status") == "pending" {
                change_pending(db, id, -1).await?;
            }
            admit(db, &g, &account).await.map_err(|_| STORAGE)?;
        }
    } else {
        let requested;
        let m = if !matches!(text(m, "status"), "accepted" | "pending") {
            if text(&g, "visibility") == "invitation" {
                return Err(StatusCode::FORBIDDEN);
            }
            requested = register(
                db,
                new_member(&g, uid, "Member", "pending", "join", ""),
                old.as_ref(),
            )
            .await?;
            change_pending(db, id, 1).await?;
            &requested
        } else {
            m
        };
        if text(m, "status") == "pending" && text(m, "requestKind") == "join" {
            let mut admins = db
                .collection::<Document>("activityMembers")
                .find(
                    doc! {"ownerType":"community","ownerId":id,"status":"accepted","role":"Admin"},
                )
                .projection(doc! {"userId":1})
                .await
                .map_err(|_| STORAGE)?;
            let mut recipients = vec![];
            while let Some(admin) = admins.try_next().await.map_err(|_| STORAGE)? {
                recipients.push(text(&admin, "userId").to_owned());
            }
            notify_members(outbox, &g, "join-requested", uid, m, recipients, false).await?;
        }
    }
    read(
        db,
        &doc! {"accountUserId":uid},
        Request::default(),
        Some(id),
        false,
    )
    .await
}
