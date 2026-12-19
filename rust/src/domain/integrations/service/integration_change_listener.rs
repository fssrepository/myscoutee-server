use super::{
    integration_event_query::mapped_resource,
    integration_webhook::{SUBSCRIPTIONS, WebhookAudience},
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    change_stream::event::OperationType,
};
use myscoutee_base::{
    common::{
        bootstrap::Error,
        changes::{Changes, DocumentChange},
    },
    domain::{
        chat::mapper::chat::{nullable, text},
        integrations::{
            McpEventSubscription,
            repository::queries,
            service::mcp_event_catalog::{ASSET_CHANGED, EVENT_CHANGED},
        },
    },
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

type Targets = HashMap<String, HashSet<String>>;
const MCP: &str = McpEventSubscription::COLLECTION;

// Subscription changes and saves use the same stream so a subscription that
// precedes a save is visible even if both arrive in the same Mongo batch.
pub fn watch(stream: &Changes, db: Database) {
    let mut queue = stream.documents(
        vec!["events", "assets", "activityMembers", SUBSCRIPTIONS, MCP],
        vec![
            "ownerUserId",
            "creatorUserId",
            "admins",
            "sourceId",
            "assetId",
            "title",
            "status",
            "startAtIso",
            "endAtIso",
            "sourceLink",
            "mode",
            "mingleConfiguration",
            "acceptedMembers",
            "pendingMembers",
            "type",
            "capacityTotal",
            "quantity",
            "ownerId",
            "ownerType",
            "userId",
            "role",
            "actionAtIso",
            "enabled",
            "eventTypes",
            "name",
            "expiresAt",
            "resourceId",
        ],
    );
    tokio::spawn(async move {
        let mut targets = None;
        while let Some(entry) = queue.recv().await {
            if matches!(entry.collection.as_str(), "" | SUBSCRIPTIONS | MCP) {
                targets = None;
                continue;
            }
            if !matches!(
                entry.operation,
                Some(OperationType::Insert | OperationType::Update | OperationType::Replace)
            ) {
                continue;
            }
            if targets.is_none() {
                match load_targets(&db).await {
                    Ok(set) => targets = Some(set),
                    Err(_) => {
                        eprintln!("Integration subscription lookup failed");
                        continue;
                    }
                }
            }
            if let Some(active) = &targets
                && !active.is_empty()
                && publish(&db, active, entry).await.is_err()
            {
                eprintln!("Integration resource change could not be queued")
            }
        }
    });
}
async fn load_targets(db: &Database) -> Result<Targets, Error> {
    let mut targets = Targets::new();
    let mut add = |name: &str, owner: &str| {
        if !owner.is_empty() && matches!(name, EVENT_CHANGED | ASSET_CHANGED) {
            targets.entry(name.into()).or_default().insert(owner.into());
        }
    };
    let names = doc! {"$in":[EVENT_CHANGED,ASSET_CHANGED]};
    let mut hooks = db
        .collection::<Document>(SUBSCRIPTIONS)
        .find(doc! {"enabled":true,"eventTypes":&names})
        .projection(doc! {"ownerUserId":1,"eventTypes":1})
        .await?;
    while let Some(row) = hooks.try_next().await? {
        for name in row
            .get_array("eventTypes")
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
        {
            add(name, text(&row, "ownerUserId"))
        }
    }
    let mut subs = db
        .collection::<Document>(MCP)
        .find(doc! {"enabled":true,"expiresAt":{"$gt":mongodb::bson::DateTime::now()},"name":names})
        .projection(doc! {"ownerUserId":1,"name":1})
        .await?;
    while let Some(row) = subs.try_next().await? {
        add(text(&row, "name"), text(&row, "ownerUserId"))
    }
    Ok(targets)
}

async fn participant_change(db: &Database, member: &Document) -> Result<Value, Error> {
    let mut change = json!({"kind":"participant","status":nullable(text(member,"status")),"role":nullable(text(member,"role")),"actionAt":nullable(text(member,"actionAtIso"))});
    let uid = text(member, "userId");
    if !uid.is_empty()
        && let Some(user) = db
            .collection::<Document>("users")
            .find_one(doc! {"userId":uid})
            .projection(doc! {"_id":0,"name":1,"age":1,"gender":1,"images":{"$slice":1}})
            .await?
    {
        let image = user
            .get_array("images")
            .ok()
            .and_then(|v| v.first())
            .and_then(|v| v.as_str())
            .and_then(nullable);
        change["participant"] = json!({"name":nullable(text(&user,"name")),"age":user.get("age"),"gender":nullable(text(&user,"gender")),"profileImage":image});
    }
    Ok(change)
}
fn document_id(id: &Bson) -> String {
    match id {
        Bson::String(s) => s.clone(),
        Bson::ObjectId(id) => id.to_hex(),
        _ => String::new(),
    }
}
async fn publish(db: &Database, targets: &Targets, entry: DocumentChange) -> Result<(), Error> {
    let (Some(raw), Some(stamp)) = (entry.id, entry.timestamp) else {
        return Ok(());
    };
    let mut query = doc! {"_id":&raw};
    let mut collection = entry.collection.as_str();
    let mut member = None;
    let mut snapshot = entry.snapshot;
    if collection == "activityMembers" {
        let row = if let Some(row) = snapshot.take() {
            row
        } else {
            let Some(row) = db
                .collection::<Document>(collection)
                .find_one(query)
                .projection(
                    doc! {"ownerType":1,"ownerId":1,"userId":1,"status":1,"role":1,"actionAtIso":1},
                )
                .await?
            else {
                return Ok(());
            };
            row
        };
        let id = text(&row, "ownerId");
        if id.is_empty() {
            return Ok(());
        }
        (collection, query) = match text(&row, "ownerType") {
            "event" => ("events", doc! {"sourceId":id}),
            "asset" => ("assets", doc! {"assetId":id}),
            _ => return Ok(()),
        };
        member = Some(row);
    }
    let (name, kind, identity, projection) = match collection {
        "events" => {
            query.insert("$expr",doc!{"$or":[{"$eq":["$ownerUserId","$creatorUserId"]},{"$in":["$ownerUserId",{"$ifNull":["$admins",[]]}]}]});
            (
                EVENT_CHANGED,
                "event",
                "sourceId",
                doc! {"sourceId":1,"ownerUserId":1,"title":1,"status":1,"startAtIso":1,"endAtIso":1,"sourceLink":1,"mode":1,"mingleConfiguration":1,"acceptedMembers":1,"pendingMembers":1},
            )
        }
        "assets" => (
            ASSET_CHANGED,
            "asset",
            "assetId",
            doc! {"assetId":1,"ownerUserId":1,"title":1,"type":1,"status":1,"capacityTotal":1,"quantity":1},
        ),
        _ => return Ok(()),
    };
    let Some(owners) = targets.get(name) else {
        return Ok(());
    };
    let mut rows = if let Some(saved) = snapshot {
        let owner = text(&saved, "ownerUserId");
        if collection == "events"
            && owner != text(&saved, "creatorUserId")
            && !saved
                .get_array("admins")
                .is_ok_and(|admins| admins.iter().any(|id| id.as_str() == Some(owner)))
        {
            return Ok(());
        }
        futures_util::future::Either::Left(futures_util::stream::iter([Ok(saved)]))
    } else {
        // Participant changes resolve the resource. Delta updates have no save image.
        futures_util::future::Either::Right(
            db.collection::<Document>(collection)
                .find(query)
                .projection(projection)
                .limit(if kind == "asset" { 1 } else { 0 })
                .await?,
        )
    };
    let mut seen = HashSet::new();
    let mut change = None;
    while let Some(row) = rows.try_next().await? {
        let owner = text(&row, "ownerUserId");
        if !owners.contains(owner) || !seen.insert(owner.to_owned()) {
            continue;
        }
        let id = nullable(text(&row, identity))
            .map(str::to_owned)
            .or_else(|| row.get("_id").map(document_id))
            .unwrap_or_default();
        if id.is_empty() {
            continue;
        }
        let audience = WebhookAudience::active(db, owner, name).await?;
        if audience.subscriptions.is_empty()
            && !queries::has_subscription(db, owner, name, mongodb::bson::DateTime::now()).await?
        {
            continue;
        }
        let mut resource = mapped_resource(db, owner, kind, &id, &row).await?;
        resource["title"] = json!(nullable(text(&row, "title")));
        let number = |key: &str| {
            row.get(key)
                .filter(|v| **v != Bson::Null)
                .map_or(json!(0), |v| json!(v))
        };
        if kind == "event" {
            resource["startAt"] = json!(nullable(text(&row, "startAtIso")));
            resource["endAt"] = json!(nullable(text(&row, "endAtIso")));
            resource["sourceLink"] = json!(nullable(text(&row, "sourceLink")));
            resource["acceptedParticipants"] = number("acceptedMembers");
            resource["pendingParticipants"] = number("pendingMembers");
        } else {
            resource["status"] = json!(nullable(text(&row, "status")));
            resource["type"] = json!(nullable(text(&row, "type")));
            resource["capacityTotal"] = number("capacityTotal");
            resource["quantity"] = number("quantity");
        }
        if let Some(member) = &member {
            if change.is_none() {
                change = Some(participant_change(db, member).await?)
            }
            resource["change"] = json!(&change);
        }
        let key = format!(
            "{}:{}:{}:{}:{id}",
            stamp.time,
            stamp.increment,
            entry.collection,
            document_id(&raw)
        );
        audience
            .enqueue(kind, &id, &resource, Some(&key), true)
            .await?;
    }
    Ok(())
}
