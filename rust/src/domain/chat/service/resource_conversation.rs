use crate::domain::{
    assets::service::asset_ownership::find_by_id_or_asset_id,
    campaigns::service::campaign_catalog::organizer_contact,
    chat::dto::chat_dtos::ServiceRequest,
    community::service::{
        announcement_directory::announcement,
        case_participants::{conversation, includes},
    },
    events::service::event_ownership::find_by_id_or_source_id,
    groups::api::base_groups::BASE_IDS,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    bson::{Bson, Document, doc},
    options::UpdateOneModel,
};
use myscoutee_base::{
    common::{distinct_ids, iso, mongo_id},
    domain::chat::{
        Chat, ChatDirectory, ChatMessage, Directory,
        mapper::{
            chat::{nullable, revision, text, unread},
            chat_message::message_initials,
        },
        service::chat::{Chats, owner_key},
    },
};
use serde_json::Value;
use std::collections::HashMap;
use time::OffsetDateTime;

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const MISSING: StatusCode = StatusCode::NOT_FOUND;

pub async fn ensure(c: &Chats<'_>, req: ServiceRequest) -> Result<Value, StatusCode> {
    let user = nullable(text(c.profile, "userId")).ok_or(StatusCode::UNAUTHORIZED)?;
    match req.service_context.trim().to_ascii_lowercase().as_str() {
        "case" => ensure_case(c, user, req.case_id.trim(), req.case_offer_id.trim()).await,
        "campaign" => ensure_campaign(c, user, req.campaign_id.trim()).await,
        "groupsupport" => ensure_announcement(c, user, req.announcement_id.trim()).await,
        kind @ ("asset" | "event") => ensure_owner(c, user, kind, &req).await,
        _ => Err(StatusCode::BAD_REQUEST),
    }
}

async fn ensure_owner(
    c: &Chats<'_>,
    user: &str,
    kind: &str,
    req: &ServiceRequest,
) -> Result<Value, StatusCode> {
    let event_id = nullable(&req.event_id).ok_or(StatusCode::BAD_REQUEST)?;
    let event = find_by_id_or_source_id(c.db, event_id)
        .await
        .map_err(|_| STORAGE)?
        .ok_or(MISSING)?;
    let sub = nullable(&req.sub_event_id);
    let asset;
    let (target, id, subject, prefix) = if kind == "asset" {
        let asset_id = nullable(&req.asset_id).ok_or(StatusCode::BAD_REQUEST)?;
        let sub_id = sub.ok_or(StatusCode::BAD_REQUEST)?;
        asset = find_by_id_or_asset_id(c.db, asset_id)
            .await
            .map_err(|_| STORAGE)?
            .ok_or(MISSING)?;
        (
            text(&asset, "ownerUserId"),
            format!("c-service-asset-{asset_id}-{sub_id}-{user}"),
            text(&asset, "title"),
            "Asset Service",
        )
    } else {
        let creator =
            nullable(text(&event, "creatorUserId")).unwrap_or_else(|| text(&event, "ownerUserId"));
        (
            creator,
            format!("c-service-event-{event_id}-{user}"),
            text(&event, "title"),
            "Event Service",
        )
    };
    let profiles = c.profiles(vec![target]).await?;
    let owner = profiles.get(target).ok_or(MISSING)?;
    if kind == "event" && nullable(&req.target_user_id).is_some_and(|v| v != target) {
        return Err(StatusCode::FORBIDDEN);
    }
    if user == target {
        return Err(StatusCode::BAD_REQUEST);
    }
    let avatar = nullable(text(owner, "initials"))
        .map(str::to_owned)
        .unwrap_or_else(|| message_initials(nullable(text(owner, "name")).unwrap_or(target)));
    let context = sub.and_then(|key| {
        event
            .get_array("subEvents")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document)
            .find(|d| text(d, "id") == key)
    });
    let start = context
        .and_then(|v| nullable(text(v, "startAt")))
        .or_else(|| nullable(text(&event, "startAtIso")));
    let end = context
        .and_then(|v| nullable(text(v, "endAt")))
        .or_else(|| nullable(text(&event, "endAtIso")));
    let title = nullable(&req.title).map(str::to_owned).unwrap_or_else(|| {
        if subject.is_empty() {
            prefix.to_owned()
        } else {
            format!("{prefix} · {subject}")
        }
    });
    let last = nullable(&req.last_message)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Service chat for {}.", nullable(subject).unwrap_or(kind)));
    let rows = Directory(c.db)
        .find_by_chat_id(&id)
        .await
        .map_err(|_| STORAGE)?;
    let members = vec![user.to_owned(), target.to_owned()];
    let fields = if let Some(row) = rows.iter().find(|r| members.contains(&r.owner_user_id)) {
        doc! {"channelType":&row.channel_type,"title":&row.title,"lastMessage":&row.last_message,"lastSenderId":&row.last_sender_id,"dateIso":&row.date_iso,
        "ownerId":&row.owner_id,"eventId":&row.event_id,"ownerStatus":&row.owner_status,"subEventId":nullable(&row.sub_event_id),"revision":revision(row)}
    } else {
        doc! {"channelType":"serviceEvent","title":title,"lastMessage":last,"lastSenderId":target,"dateIso":iso(OffsetDateTime::now_utc()),
        "ownerId":event_id,"eventId":event_id,"ownerStatus":event.get_str("status").ok(),"subEventId":sub,"revision":1i64}
    };
    let collection = c.db.collection::<Document>(Chat::COLLECTION);
    for recipient in &members {
        let changes = doc! {"memberIds":&members,"avatar":&avatar,"contextStartAtIso":start,"contextEndAtIso":end};
        if let Some(row) = rows.iter().find(|r| r.owner_user_id == *recipient) {
            if row.member_ids == members
                && row.avatar == avatar
                && nullable(&row.context_start_at_iso) == start
                && nullable(&row.context_end_at_iso) == end
            {
                continue;
            }
            collection
                .update_one(
                    doc! {"_id":&row.mongo_id},
                    doc! {"$set":changes,"$inc":{"revision":1i64}},
                )
                .await
                .map_err(|_| STORAGE)?;
        } else {
            let unread = if rows.is_empty() {
                0
            } else {
                c.db.collection::<Document>(ChatMessage::COLLECTION)
     .count_documents(doc!{"chatId":&id,"senderAvatar.id":{"$ne":recipient},"readBy.id":{"$ne":recipient}}).await.map_err(|_|STORAGE)?.min(i32::MAX as u64) as i32
            };
            let mut insert = fields.clone();
            insert.extend(doc! {"id":&id,"ownerUserId":recipient,"unread":unread});
            collection
                .update_one(
                    doc! {"_id":owner_key(recipient,&id)},
                    doc! {"$setOnInsert":insert,"$set":changes},
                )
                .upsert(true)
                .await
                .map_err(|_| STORAGE)?;
        }
    }
    remove_stale_copies(c, &rows, &members).await?;
    c.by_id(&id).await
}

async fn remove_stale_copies(
    c: &Chats<'_>,
    rows: &[Chat],
    members: &[String],
) -> Result<(), StatusCode> {
    for row in rows
        .iter()
        .filter(|row| !members.contains(&row.owner_user_id))
    {
        // Only the writer that removed the copy decrements its owner's unread counters.
        if let Some(old) =
            c.db.collection::<Chat>(Chat::COLLECTION)
                .find_one_and_delete(
                    doc! {"_id":&row.mongo_id,"id":&row.chat_id,"ownerUserId":&row.owner_user_id},
                )
                .await
                .map_err(|_| STORAGE)?
        {
            c.adjust_counters(&old, -unread(&old)).await?;
        }
    }
    Ok(())
}

async fn sync_resource(
    c: &Chats<'_>,
    id: &str,
    channel: &str,
    owner: Option<&str>,
    title: &str,
    offer: Option<&str>,
    members: Vec<String>,
) -> Result<(), StatusCode> {
    let rows = Directory(c.db)
        .find_by_chat_id(id)
        .await
        .map_err(|_| STORAGE)?;
    let members = distinct_ids(members.iter().map(String::as_str));
    let existing: HashMap<_, _> = rows
        .iter()
        .map(|r| (&r.owner_user_id, &r.mongo_id))
        .collect();
    let avatar = if channel == "case" { "C" } else { "W" };
    let now = iso(OffsetDateTime::now_utc());
    let mut writes = Vec::with_capacity(members.len());
    let collection = c.db.collection::<Document>(Chat::COLLECTION);
    for member in &members {
        let key = existing
            .get(member)
            .copied()
            .cloned()
            .unwrap_or_else(|| owner_key(member, id));
        let insert = doc! {"id":id,"ownerUserId":member,"unread":0,"lastMessage":"","lastSenderId":"","dateIso":&now,"avatar":avatar};
        let fields = doc! {"channelType":channel,"ownerId":owner,"title":title,"caseOfferId":offer,"memberIds":&members};
        writes.push(
            UpdateOneModel::builder()
                .namespace(collection.namespace())
                .filter(doc! {"_id":key})
                .update(doc! {"$setOnInsert":insert,"$set":fields,"$inc":{"revision":1i64}})
                .upsert(true)
                .build(),
        );
    }
    if !writes.is_empty() {
        c.db.client()
            .bulk_write(writes)
            .ordered(false)
            .await
            .map_err(|_| STORAGE)?;
    }
    remove_stale_copies(c, &rows, &members).await
}

async fn ensure_campaign(c: &Chats<'_>, user: &str, id: &str) -> Result<Value, StatusCode> {
    let (row, rated) = organizer_contact(c.db, id, user, text(c.profile, "workspaceGroupId"))
        .await
        .map_err(|_| STORAGE)?
        .ok_or(MISSING)?;
    if !rated {
        return Err(StatusCode::FORBIDDEN);
    }
    let key = format!("c-campaign-{id}-{user}");
    sync_resource(
        c,
        &key,
        "campaign",
        Some(id),
        text(&row, "title"),
        None,
        vec![user.into(), text(&row, "ownerUserId").into()],
    )
    .await?;
    c.by_id(&key).await
}

async fn ensure_announcement(c: &Chats<'_>, user: &str, id: &str) -> Result<Value, StatusCode> {
    let row = announcement(c.db, id)
        .await
        .map_err(|_| STORAGE)?
        .ok_or(MISSING)?;
    let group = nullable(text(c.profile, "workspaceGroupId")).ok_or(MISSING)?;
    if text(&row, "status") != "published" || text(&row, "communityId") != group {
        return Err(MISSING);
    }
    let live=c.db.collection::<Document>("communityGroups").find_one(doc!{"_id":mongo_id::value(group),"lifecycleStatus":{"$nin":["deleted","under-review"]}}).await.map_err(|_|STORAGE)?.ok_or(StatusCode::FORBIDDEN)?;
    let owner = text(&live, "ownerUserId");
    let account = nullable(text(c.profile, "accountUserId")).unwrap_or(user);
    let roster:Vec<_>=c.db.collection::<Document>("activityMembers")
   .find(doc!{"ownerType":"community","ownerId":group,"userId":{"$in":[account,owner]},"status":"accepted"})
   .projection(doc!{"userId":1,"role":1}).await.map_err(|_|STORAGE)?.try_collect().await.map_err(|_|STORAGE)?;
    if !roster.iter().any(|r| text(r, "userId") == account) {
        return Err(StatusCode::FORBIDDEN);
    }
    let admin = format!("group:{group}:{owner}");
    if admin == user
        || !roster
            .iter()
            .any(|r| text(r, "userId") == owner && text(r, "role") == "Admin")
        || !c.profiles(vec![&admin]).await?.contains_key(&admin)
    {
        return Err(StatusCode::CONFLICT);
    }
    let key = format!("c-moderation-group-{user}");
    sync_resource(
        c,
        &key,
        "groupSupport",
        None,
        text(&live, "name"),
        None,
        vec![user.into(), admin],
    )
    .await?;
    c.by_id(&key).await
}

async fn ensure_case(
    c: &Chats<'_>,
    user: &str,
    id: &str,
    offer: &str,
) -> Result<Value, StatusCode> {
    if text(c.profile, "workspaceGroupId") != BASE_IDS[1] {
        return Err(MISSING);
    }
    let case = conversation(c.db, id)
        .await
        .map_err(|_| STORAGE)?
        .ok_or(MISSING)?;
    let account = nullable(text(c.profile, "accountUserId")).unwrap_or(user);
    if !includes(&case, account, offer) {
        return Err(MISSING);
    }
    sync_case(c, id, &case).await?;
    let key = if offer.is_empty() {
        format!("c-case-{id}")
    } else {
        format!("c-case-offer-{id}-{offer}")
    };
    c.by_id(&key).await
}

pub async fn sync_case(c: &Chats<'_>, id: &str, case: &Document) -> Result<(), StatusCode> {
    let accounts: Vec<_> = case
        .get_array("participantAccountIds")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_str)
        .collect();
    let mut profiles =
        c.db.collection::<Document>("users")
            .find(doc! {"workspaceGroupId":BASE_IDS[1],"accountUserId":{"$in":accounts.clone()}})
            .projection(doc! {"accountUserId":1,"userId":1})
            .await
            .map_err(|_| STORAGE)?;
    let mut by_account = HashMap::new();
    while let Some(row) = profiles.try_next().await.map_err(|_| STORAGE)? {
        by_account
            .entry(text(&row, "accountUserId").to_owned())
            .or_insert_with(|| text(&row, "userId").to_owned());
    }
    let members = |offer: &str| {
        accounts
            .iter()
            .filter(|a| includes(case, a, offer))
            .filter_map(|a| by_account.get(*a).cloned())
            .collect::<Vec<_>>()
    };
    let title = text(case, "title");
    sync_resource(
        c,
        &format!("c-case-{id}"),
        "case",
        Some(id),
        title,
        None,
        members(""),
    )
    .await?;
    for offer in case
        .get_array("offers")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
    {
        let Some(key) = nullable(text(offer, "id")).or_else(|| nullable(text(offer, "_id"))) else {
            continue;
        };
        let amount = match offer.get("amount") {
            Some(Bson::Double(n)) => n.to_string(),
            Some(Bson::Int32(n)) => n.to_string(),
            Some(Bson::Int64(n)) => n.to_string(),
            _ => "0".into(),
        };
        let subject = format!("{title} · {amount} {}", text(offer, "currency"));
        sync_resource(
            c,
            &format!("c-case-offer-{id}-{key}"),
            "case",
            Some(id),
            &subject,
            Some(key),
            members(key),
        )
        .await?;
    }
    Ok(())
}

pub async fn sync_main_event_chat(
    c: &Chats<'_>,
    event: &Document,
    participants: &[String],
) -> Result<(), StatusCode> {
    sync_published_main_event_chat(c, event, participants)
        .await
        .map(|_| ())
}

pub async fn sync_published_main_event_chat(
    c: &Chats<'_>,
    event: &Document,
    participants: &[String],
) -> Result<Vec<String>, StatusCode> {
    let id = text(event, "sourceId");
    let mut members = distinct_ids(participants.iter().map(String::as_str));
    let mut created = Vec::new();
    if id.is_empty() || members.is_empty() {
        return Ok(created);
    }
    members.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let existing = Directory(c.db)
        .find_by_chat_id(id)
        .await
        .map_err(|_| STORAGE)?;
    let mut owners = HashMap::new();
    for row in &existing {
        owners.entry(&row.owner_user_id).or_insert(row);
    }
    let start = text(event, "startAtIso");
    let end = text(event, "endAtIso");
    let now = iso(OffsetDateTime::now_utc());
    let collection = c.db.collection::<Document>(Chat::COLLECTION);
    let mut writes = Vec::with_capacity(members.len());
    for uid in &members {
        let mut insert = doc! {"id":id,"ownerUserId":uid,"unread":0,"lastMessage":"","lastSenderId":null,"dateIso":&now};
        let mut fields = doc! {"avatar":nullable(text(event,"avatar")).unwrap_or("SY"),"title":nullable(text(event,"title")).unwrap_or("Random Room"),"channelType":"mainEvent","ownerId":id,"eventId":id,"ownerStatus":"A","memberIds":&members,"contextStartAtIso":nullable(start),"contextEndAtIso":nullable(end)};
        // Joining alone does not revise the event window. Message writes own unread and summary fields.
        let key = if let Some(row) = owners.get(uid) {
            if row.context_start_at_iso != start || row.context_end_at_iso != end {
                fields.insert("revision", revision(row) + 1);
            } else if row.revision.unwrap_or_default() < 1 {
                fields.insert("revision", 1i64);
            }
            row.mongo_id.clone()
        } else {
            created.push(uid.clone());
            insert.insert("revision", 1i64);
            owner_key(uid, id)
        };
        let update = doc! {"$setOnInsert":insert,"$set":fields,"$unset":{"subEventId":"","groupId":"","distanceKm":"","distanceMetersExact":"","supportCase":""}};
        writes.push(
            UpdateOneModel::builder()
                .namespace(collection.namespace())
                .filter(doc! {"_id":key})
                .update(update)
                .upsert(true)
                .build(),
        );
    }
    c.db.client()
        .bulk_write(writes)
        .ordered(false)
        .await
        .map_err(|_| STORAGE)?;
    remove_stale_copies(c, &existing, &members).await?;
    Ok(created)
}

pub async fn post_system_message(
    c: &Chats<'_>,
    id: &str,
    body: &str,
    kind: &str,
) -> Result<(), StatusCode> {
    system_message(c, id, body, kind, false).await
}

pub async fn ensure_initial_system_message(
    c: &Chats<'_>,
    id: &str,
    body: &str,
    kind: &str,
) -> Result<(), StatusCode> {
    system_message(c, id, body, nullable(kind).unwrap_or("welcome"), true).await
}

async fn system_message(
    c: &Chats<'_>,
    id: &str,
    body: &str,
    kind: &str,
    initial: bool,
) -> Result<(), StatusCode> {
    use myscoutee_base::domain::chat::{ChatAvatarRecord, service::chat::Snapshot};
    let (id, body) = (id.trim(), body.trim());
    if id.is_empty() || body.is_empty() {
        return Ok(());
    }
    let records = Directory(c.db)
        .find_by_chat_id(id)
        .await
        .map_err(|_| STORAGE)?;
    if records.is_empty() {
        return Ok(());
    }
    let mut snapshot = Snapshot {
        records,
        actor: Document::new(),
        viewer: 0,
    };
    c.ensure_owners(&mut snapshot, "").await?;
    let now = OffsetDateTime::now_utc();
    let message = ChatMessage {
        chat_id: id.into(),
        id: if initial {
            format!("system:{kind}")
        } else {
            uuid::Uuid::new_v4().to_string()
        },
        client_id: nullable(kind).unwrap_or("system").into(),
        sender: if initial {
            "MyScoutee System"
        } else {
            "System"
        }
        .into(),
        sender_avatar: Some(ChatAvatarRecord {
            id: String::new(),
            initials: "MS".into(),
            gender: "system".into(),
        }),
        text: body.into(),
        time: format!(
            "{}:{:02} {}",
            (now.hour() + 11) % 12 + 1,
            now.minute(),
            if now.hour() < 12 { "AM" } else { "PM" }
        ),
        sent_at_iso: iso(now),
        mine: Some(false),
        ..Default::default()
    };
    c.insert_message(
        &snapshot.records,
        message,
        "",
        initial,
        Some(if initial {
            ("chat.message.system.initial", kind)
        } else {
            ("chat.message.system", "system")
        }),
    )
    .await?;
    Ok(())
}
