use crate::domain::accounts::service::account_support_case_counter;
use axum::http::StatusCode;
use mongodb::bson::{self, doc};
use myscoutee_base::{
    common::iso,
    domain::{
        access::access_control::allows,
        administration::{AdminTelemetryEvent, service::admin_telemetry},
        chat::{
            Chat, SupportCaseAssigneeRecord, SupportCaseRecord,
            mapper::{
                chat::{support, text},
                chat_message::message_initials,
            },
            service::chat::{Chats, admin},
        },
    },
};
use serde_json::Value;
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
pub async fn update(
    c: &Chats<'_>,
    id: &str,
    subject: &str,
    action: &str,
) -> Result<Value, StatusCode> {
    let id = id.trim();
    if id.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut snap = c.require(id).await.map_err(|s| {
        if s == StatusCode::NOT_FOUND {
            StatusCode::FORBIDDEN
        } else {
            s
        }
    })?;
    let u = &snap.actor;
    let actor = text(u, "userId").to_owned();
    let base = text(u, "workspaceGroupId").to_owned();
    if !admin(u) || !support(snap.chat()) || snap.chat().support_base_group_id != base {
        return Err(StatusCode::FORBIDDEN);
    }
    let subject = if subject.trim().is_empty() {
        &actor
    } else {
        subject.trim()
    };
    if !allows(
        c.db,
        "chat.support.manage",
        &actor,
        subject,
        id,
        &[("actorCanManageSupportChat", true)],
    )
    .await
    .map_err(|_| STORAGE)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let action = action.trim().to_ascii_lowercase();
    let status = match action.as_str() {
        "pick" => "picked",
        "solve" => "solved",
        "block" => "blocked",
        "reopen" | "unpick" => "pending",
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    let assignee = (status != "pending").then(|| {
        let name = match text(u, "name") {
            "" => actor.as_str(),
            s => s,
        };
        let initials = match text(u, "initials") {
            "" => message_initials(name),
            s => s.into(),
        };
        SupportCaseAssigneeRecord {
            user_id: actor.clone(),
            name: name.into(),
            initials,
        }
    });
    let state = SupportCaseRecord {
        status: status.into(),
        assignee,
        updated_at_iso: iso(OffsetDateTime::now_utc()),
    };
    let state = bson::to_document(&state).map_err(|_| STORAGE)?;
    c.ensure_owners(&mut snap, "").await?;
    let rows = c.db.collection::<Chat>(Chat::COLLECTION);
    for chat in &snap.records {
        if chat.support_base_group_id != base || !support(chat) {
            continue;
        }
        let owner = match chat.owner_id.trim() {
            "" => id,
            s => s,
        };
        rows.update_one(
            doc! {"_id":&chat.mongo_id,"id":id},
            doc! {"$set":{"supportCase":&state,"channelType":"appSupport","ownerId":owner}},
        )
        .await
        .map_err(|_| STORAGE)?;
    }
    account_support_case_counter::refresh(c.db)
        .await
        .map_err(|_| STORAGE)?;
    admin_telemetry::record(
        c.redis,
        c.demo,
        None,
        AdminTelemetryEvent {
            event_key: format!("admin.support.case.{action}"),
            domain: "support".into(),
            entity_id: id.into(),
            actor_user_id: actor,
            ..Default::default()
        },
    )
    .await;
    c.by_id(id).await
}

use crate::domain::groups::service::group_directory::workspaces;
use mongodb::{bson::Document, options::ReturnDocument};
use myscoutee_base::domain::chat::{
    ChatAvatarRecord, ChatMessage,
    mapper::{chat::nullable, chat_message::gender},
    repository::queries,
    service::chat::owner_key,
};

pub async fn send_admin_support_message(
    c: &Chats<'_>,
    target: &Document,
    req: &Document,
    status: &str,
) -> Result<Value, StatusCode> {
    let target_id = text(target, "userId");
    let actor = text(req, "adminUserId");
    let body = text(req, "text");
    if target_id.is_empty() || actor.is_empty() || body.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let moderator =
        c.db.collection::<Document>("users")
            .find_one(doc! {"userId":actor})
            .await
            .map_err(|_| STORAGE)?
            .unwrap_or_default();
    let workspace = text(target, "workspaceGroupId");
    let group = if workspace.is_empty() {
        None
    } else {
        workspaces(c.db, Some(&[workspace.to_owned()]))
            .await
            .map_err(|_| STORAGE)?
            .remove(workspace)
    };
    let base = group
        .as_ref()
        .and_then(|w| w.base_id.as_deref())
        .unwrap_or_default();
    let app = admin(&moderator);
    let admin_group = text(&moderator, "workspaceGroupId");
    if app && admin_group != base {
        return Err(StatusCode::NOT_FOUND);
    }
    let group_case = !workspace.is_empty() && !app;
    if group_case && admin_group != workspace {
        return Err(StatusCode::FORBIDDEN);
    }
    let (id, title, channel) = if group_case {
        (
            format!("c-moderation-group-{target_id}"),
            group
                .as_ref()
                .and_then(|w| nullable(&w.name))
                .unwrap_or(workspace),
            "groupSupport",
        )
    } else {
        (
            format!("c-support-admin-{target_id}"),
            "MyScoutee Support",
            "appSupport",
        )
    };
    let stable = nullable(text(req, "id"));
    if let Some(key) = stable
        && let Some(previous) = queries::message(c.db, &id, key)
            .await
            .map_err(|_| STORAGE)?
    {
        return c.message_dto(&previous, actor, false).await;
    }
    let key = stable
        .map(str::to_owned)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let name = nullable(text(req, "adminName"))
        .or_else(|| nullable(text(&moderator, "name")))
        .unwrap_or(actor);
    let initials = nullable(text(req, "adminInitials"))
        .or_else(|| nullable(text(&moderator, "initials")))
        .map(str::to_owned)
        .unwrap_or_else(|| message_initials(name));
    let target_name = nullable(text(target, "name")).unwrap_or(target_id);
    let now = OffsetDateTime::now_utc();
    let stamp = iso(now);
    let state = SupportCaseRecord {
        status: status.into(),
        updated_at_iso: stamp.clone(),
        assignee: Some(SupportCaseAssigneeRecord {
            user_id: actor.into(),
            name: name.into(),
            initials: initials.clone(),
        }),
    };
    let state = bson::to_document(&state).map_err(|_| STORAGE)?;
    let mut records = Vec::new();
    let rows = c.db.collection::<Chat>(Chat::COLLECTION);
    for owner in myscoutee_base::common::distinct_ids([target_id, actor]) {
        let (avatar, label) = if owner == actor {
            (
                nullable(text(target, "initials"))
                    .map(str::to_owned)
                    .unwrap_or_else(|| message_initials(target_name)),
                format!("{title} · {target_name}"),
            )
        } else {
            (initials.clone(), title.to_owned())
        };
        let mut fields = doc! {"memberIds":[target_id,actor],"channelType":channel,"avatar":avatar,"title":label,"ownerId":null,"supportCase":null};
        if !group_case {
            fields.insert("ownerId", &id);
            fields.insert("supportCase", &state);
            fields.insert("supportBaseGroupId", nullable(admin_group));
        }
        let initial = doc! {"_id":owner_key(&owner,&id),"unread":0,"lastMessage":"","lastSenderId":"","dateIso":&stamp};
        let saved = rows
            .find_one_and_update(
                doc! {"id":&id,"ownerUserId":owner},
                doc! {"$set":fields,"$setOnInsert":initial},
            )
            .upsert(true)
            .return_document(ReturnDocument::After)
            .await
            .map_err(|_| STORAGE)?
            .ok_or(STORAGE)?;
        records.push(saved);
    }
    if !group_case {
        account_support_case_counter::refresh(c.db)
            .await
            .map_err(|_| STORAGE)?;
    }
    let message = ChatMessage {
        chat_id: id,
        id: key,
        sender: name.into(),
        sender_avatar: Some(ChatAvatarRecord {
            id: actor.into(),
            initials,
            gender: gender(text(&moderator, "gender")).into(),
        }),
        text: body.into(),
        time: format!(
            "{}:{:02} {}",
            (now.hour() + 11) % 12 + 1,
            now.minute(),
            if now.hour() < 12 { "AM" } else { "PM" }
        ),
        sent_at_iso: stamp,
        mine: Some(false),
        ..Default::default()
    };
    c.insert_message(
        &records,
        message,
        actor,
        stable.is_some(),
        stable.is_none().then_some(("chat.message.sent", actor)),
    )
    .await
}
