use axum::http::StatusCode;
use mongodb::bson::{Document, doc};
use myscoutee_base::{
    common::distinct_ids,
    domain::chat::{
        Chat, ChatDirectory, ContactChatAccess, Directory,
        mapper::{
            chat::{revision, text},
            chat_message,
        },
        pair_id,
        repository::queries,
        service::chat::{Chats, owner_key},
    },
};
use serde_json::Value;

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

// The share picker needs all active selections from this sender, including older shares.
pub async fn shared_messages(c: &Chats<'_>, id: &str, kind: &str) -> Result<Value, StatusCode> {
    let snapshot = c.require(id).await?;
    if !matches!(kind, "event" | "asset") {
        return Err(StatusCode::BAD_REQUEST);
    }
    let viewer = text(&snapshot.actor, "userId");
    let messages = queries::active_shares(c.db, &snapshot.chat().chat_id, viewer, kind)
        .await
        .map_err(|_| STORAGE)?;
    let ids = chat_message::profile_ids(&messages);
    let profiles = c.profiles(ids.iter().map(String::as_str).collect()).await?;
    Ok(Value::Array(
        messages
            .iter()
            .map(|m| chat_message::message(m, viewer, &profiles, c.presentation.system_text))
            .collect(),
    ))
}

fn participants(copies: &[Chat]) -> Vec<String> {
    distinct_ids(
        copies
            .iter()
            .flat_map(|c| c.member_ids.iter().map(String::as_str)),
    )
}

pub async fn add_contact_chat_members(
    c: &Chats<'_>,
    id: &str,
    requested: &[String],
) -> Result<Value, StatusCode> {
    let snapshot = c.require(id).await?;
    let chat = snapshot.chat();
    let actor = text(&snapshot.actor, "userId");
    let account = text(&snapshot.actor, "accountUserId");
    if chat.channel_type != "contact" || (!account.is_empty() && account != actor) {
        return Err(StatusCode::FORBIDDEN);
    }
    if requested.iter().any(|id| id.trim().is_empty()) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let targets = distinct_ids(requested.iter().map(String::as_str));
    if targets.len() > 100 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let id = &chat.chat_id;
    if targets.is_empty() {
        return c.by_id(id).await;
    }
    let additions: Vec<_> = targets
        .iter()
        .filter(|target| !chat.member_ids.iter().any(|m| m.trim() == target.as_str()))
        .map(String::as_str)
        .collect();
    let collection = c.db.collection::<Document>(Chat::COLLECTION);
    if !additions.is_empty() {
        c.contact_profiles(actor, &additions, false).await?;
        let consents: Vec<_> = additions
            .iter()
            .map(|target| pair_id(actor, target))
            .collect();
        let approved =
            c.db.collection::<Document>(ContactChatAccess::COLLECTION)
                .count_documents(doc! {"_id":{"$in":consents},"status":"approved"})
                .await
                .map_err(|_| STORAGE)?;
        if approved != additions.len() as u64 {
            return Err(StatusCode::FORBIDDEN);
        }
        collection
            .update_many(
                doc! {"id":id},
                doc! {"$addToSet":{"memberIds":{"$each":additions}},"$inc":{"revision":1i64}},
            )
            .await
            .map_err(|_| STORAGE)?;
    }
    let directory = Directory(c.db);
    let copies = directory.find_by_chat_id(id).await.map_err(|_| STORAGE)?;
    if copies.is_empty() {
        return Err(STORAGE);
    }
    let original = participants(&copies);
    // Retrying an interrupted invitation creates missing copies without rewriting counters.
    for owner in targets {
        let fields = doc! {"id":id,"ownerUserId":&owner,"channelType":"contact","memberIds":&original,"title":&chat.title,"avatar":&chat.avatar,
        "lastMessage":&chat.last_message,"lastSenderId":&chat.last_sender_id,"unread":0,"revision":revision(chat)+1,"dateIso":&chat.date_iso};
        collection
            .update_one(
                doc! {"_id":owner_key(&owner,id)},
                doc! {"$setOnInsert":fields},
            )
            .upsert(true)
            .await
            .map_err(|_| STORAGE)?;
    }
    let copies = directory.find_by_chat_id(id).await.map_err(|_| STORAGE)?;
    let merged = distinct_ids(
        original
            .iter()
            .chain(participants(&copies).iter())
            .map(String::as_str),
    );
    collection
        .update_many(
            doc! {"id":id},
            doc! {"$addToSet":{"memberIds":{"$each":merged}}},
        )
        .await
        .map_err(|_| STORAGE)?;
    c.by_id(id).await
}
