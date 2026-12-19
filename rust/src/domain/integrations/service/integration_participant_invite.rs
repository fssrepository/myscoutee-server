use super::integration_event_query::owned_event;
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    groups::service::{community_group_members::require_admin, community_group_reads::actor},
    payments::service::affiliate::affiliate_code,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database, IndexModel,
    bson::{Bson, Document, doc},
    options::{IndexOptions, UpdateOneModel},
};
use myscoutee_base::{
    common::{iso, security::crypto::signatures::sha256},
    domain::{
        chat::mapper::chat::text,
        integrations::service::{
            integration_public_endpoint::resolve_endpoint, integration_token::random_value,
        },
    },
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

pub(super) const INVITES: &str = "integrationParticipantInvites";
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
pub async fn ensure_indexes(db: &Database) -> mongodb::error::Result<()> {
    db.collection::<Document>(INVITES)
        .create_index(
            IndexModel::builder()
                .keys(doc! {"tokenHash":1})
                .options(
                    IndexOptions::builder()
                        .name("tokenHash".to_owned())
                        .unique(true)
                        .build(),
                )
                .build(),
        )
        .await?;
    for kind in ["external", "internal"] {
        let mut keys = doc! {"ownerUserId":1,"resourceType":1};
        keys.insert(format!("{kind}Id"), 1);
        db.collection::<Document>(super::integration_participant_claim::EXTERNAL_IDS)
            .create_index(
                IndexModel::builder()
                    .keys(keys)
                    .options(
                        IndexOptions::builder()
                            .name(format!("integration_external_id_owner_resource_{kind}"))
                            .unique(true)
                            .build(),
                    )
                    .build(),
            )
            .await?;
    }
    Ok(())
}

pub(super) fn digest(value: &str) -> String {
    sha256(value.as_bytes())
        .trim_start_matches("sha256:")
        .to_owned()
}
async fn invitation_url(
    db: &Database,
    owner: &str,
    kind: &str,
    id: &str,
) -> Result<(String, String), StatusCode> {
    let code = affiliate_code(db, owner).await.map_err(|_| STORAGE)?;
    let endpoint = resolve_endpoint(db).await.map_err(|_| STORAGE)?;
    let group = if kind == "community" {
        id.to_owned()
    } else {
        let user = db
            .collection::<Document>("users")
            .find_one(doc! {"userId":owner})
            .projection(doc! {"workspaceGroupId":1})
            .await
            .map_err(|_| STORAGE)?
            .unwrap_or_default();
        text(&user, "workspaceGroupId").to_owned()
    };
    let mut mode = "dating".to_owned();
    if !group.is_empty() {
        let g = db
            .collection::<Document>("communityGroups")
            .find_one(doc! {"_id":group})
            .projection(doc! {"groupType":1})
            .await
            .map_err(|_| STORAGE)?
            .unwrap_or_default();
        let k = text(&g, "groupType");
        if matches!(k, "community" | "work") {
            mode = k.to_owned()
        }
    }
    Ok((format!("{}/game?affiliate={code}", endpoint.origin), mode))
}

pub async fn create(
    db: &Database,
    profile: &Document,
    owner: &str,
    kind: &str,
    id: &str,
    participants: Vec<String>,
) -> Result<Value, StatusCode> {
    let mut prefix = format!("{owner}\n");
    if kind == "community" {
        let account = actor(db, profile).await?;
        require_admin(db, &account, id).await?;
        prefix.push_str("community\n");
    } else {
        db.collection::<Document>("events")
            .find_one(owned_event(owner, id))
            .projection(doc! {"_id":1})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::NOT_FOUND)?;
        if !event_member_allowed(db, "event.member.invite", id, profile)
            .await
            .map_err(|_| STORAGE)?
        {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    if participants.is_empty() || participants.len() > 1000 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut keys = vec![];
    let mut seen = HashSet::new();
    let mut writes = vec![];
    let now = iso(OffsetDateTime::now_utc());
    let invites = db.collection::<Document>(INVITES);
    for raw in &participants {
        let participant = raw.trim();
        if participant.is_empty()
            || participant.encode_utf16().count() > 200
            || !seen.insert(participant)
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let key = digest(&format!("{prefix}{id}\n{participant}"));
        let token = random_value("")?;
        let entry = doc! {"ownerUserId":owner,"eventId":id,"ownerType":kind,"participantId":participant,"token":&token,"tokenHash":digest(&token),"createdAtIso":&now};
        writes.push(
            UpdateOneModel::builder()
                .namespace(invites.namespace())
                .filter(doc! {"_id":&key})
                .update(doc! {"$setOnInsert":entry})
                .upsert(true)
                .build(),
        );
        keys.push(key);
    }
    db.client()
        .bulk_write(writes)
        .ordered(false)
        .await
        .map_err(|_| STORAGE)?;
    let mut cursor = invites
        .find(doc! {"_id":{"$in":&keys}})
        .await
        .map_err(|_| STORAGE)?;
    let mut by_id = HashMap::new();
    while let Some(row) = cursor.try_next().await.map_err(|_| STORAGE)? {
        by_id.insert(text(&row, "_id").to_owned(), row);
    }
    let (url, mode) = invitation_url(db, owner, kind, id).await?;
    let mut items = vec![];
    for key in keys {
        let row = by_id.get(&key).ok_or(STORAGE)?;
        let token = text(row, "token");
        items.push(json!({"id":text(row,"participantId"),"inviteUrl":format!("{url}&mode={mode}&partnerInvite={token}"),"claimed":!matches!(row.get("claimedUserId"),None|Some(Bson::Null))}));
    }
    Ok(json!({"items":items}))
}

pub(super) async fn insert_or_load(
    c: &mongodb::Collection<Document>,
    filter: Document,
    row: Document,
) -> Result<Option<Document>, StatusCode> {
    use mongodb::{
        error::{ErrorKind, WriteFailure},
        options::ReturnDocument,
    };
    let result = c
        .find_one_and_update(filter.clone(), doc! {"$setOnInsert":row})
        .upsert(true)
        .return_document(ReturnDocument::After)
        .await;
    match result {
        Ok(doc) => Ok(doc),
        Err(e) => {
            // findAndModify can surface duplicate keys as a command error.
            let code = match e.kind.as_ref() {
                ErrorKind::Command(error) => error.code,
                ErrorKind::Write(WriteFailure::WriteError(error)) => error.code,
                _ => return Err(STORAGE),
            };
            if code != 11000 {
                return Err(STORAGE);
            }
            c.find_one(filter).await.map_err(|_| STORAGE)
        }
    }
}

pub async fn external_link(
    db: &Database,
    user: &Document,
    kind: &str,
    id: &str,
) -> Result<Value, StatusCode> {
    use crate::domain::events::service::activities_events::visible_detail;
    let owner = match kind {
        "community" => {
            let account = actor(db, user).await?;
            require_admin(db, &account, id).await?;
            text(&account, "userId").to_owned()
        }
        "event" => {
            visible_detail(db, user, id)
                .await
                .map_err(|_| STORAGE)?
                .ok_or(StatusCode::NOT_FOUND)?;
            text(user, "userId").to_owned()
        }
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    let key = digest(&format!("{owner}\nshared-invite\n{kind}\n{id}"));
    let token = random_value("")?;
    let filter = doc! {"_id":key};
    let c = db.collection::<Document>(INVITES);
    let row = doc! {"ownerUserId":&owner,"ownerType":kind,"eventId":id,"reusable":true,"token":&token,"tokenHash":digest(&token),"createdAtIso":iso(OffsetDateTime::now_utc())};
    let stored = insert_or_load(&c, filter, row).await?.ok_or(STORAGE)?;
    let (url, mode) = invitation_url(db, &owner, kind, id).await?;
    let token = text(&stored, "token");
    Ok(json!({"url":format!("{url}&partnerInvite={token}&mode={mode}")}))
}
