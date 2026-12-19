use super::feedback_counter_work::text;
use crate::domain::{
    community::service::community_access::actor,
    community::service::community_case_counter_work::finish_changes,
    groups::api::base_groups::BASE_IDS,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result as DbResult,
    options::ReturnDocument,
};
use myscoutee_base::{
    common::{
        changes::{Changes, Subscription},
        iso, receipt_id,
    },
    domain::{
        accounts::profile_strings,
        notifications::{NotificationDelivery, NotificationIntent},
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use time::OffsetDateTime;
use tokio::time::Instant;

pub(super) const EVALUATIONS: &str = "feedbackEvaluations";
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const CRITERIA: [&str; 4] = ["quality", "reliability", "communication", "value"];
const GROUP: &str = BASE_IDS[1];

#[derive(Deserialize)]
pub struct Command {
    action: Option<String>,
    criteria: Option<BTreeMap<String, f64>>,
    comment: Option<String>,
}

pub async fn stats(db: &Database, provider: &str) -> DbResult<Value> {
    let filter = doc! {"baseGroupId":GROUP,"providerAccountId":provider,"status":"feedbacked"};
    let mut fields = doc! {"_id":null,"count":{"$sum":1},"average":{"$avg":"$average"}};
    for k in CRITERIA {
        fields.insert(k, doc! {"$avg":format!("$criteria.{k}")});
    }
    let Some(row) = db
        .collection::<Document>(EVALUATIONS)
        .aggregate([doc! {"$match":filter}, doc! {"$group":fields}])
        .await?
        .try_next()
        .await?
    else {
        return Ok(json!({"count":0,"average":0,"criteria":{}}));
    };
    let mut values = json!({});
    for k in CRITERIA {
        values[k] = json!(row.get(k));
    }
    Ok(json!({"count":row.get("count"),"average":row.get("average"),"criteria":values}))
}

async fn reviewer_profiles(db: &Database, account: &str) -> DbResult<Vec<String>> {
    let mut rows = db
        .collection::<Document>("users")
        .find(doc! {"workspaceGroupId":GROUP,"accountUserId":account})
        .projection(doc! {"userId":1})
        .await?;
    let mut ids = vec![];
    while let Some(row) = rows.try_next().await? {
        ids.push(text(&row, "userId").to_owned());
    }
    Ok(ids)
}

fn counter_state(
    id: &str,
    viewer: &str,
    provider: &str,
    status: &str,
    previous: &Document,
    ids: Vec<String>,
) -> Document {
    let revision = match previous.get("revision") {
        Some(Bson::Int64(v)) => *v,
        Some(Bson::Int32(v)) => i64::from(*v),
        _ => 0,
    } + 1;
    let prior = text(previous, "status");
    let source = format!("feedbackEvaluation-{}", receipt_id(id));
    let change = |bucket: &str| i32::from(status == bucket) - i32::from(prior == bucket);
    let entry = |uid: &str, workspace: Option<&str>, deltas: Document| doc! {"userId":uid,"workspaceGroupId":workspace,"sourceKey":&source,"revision":revision,"deltas":deltas};
    let mut buckets = doc! {format!("feedbackEvaluation_{status}"):change(status)};
    if !prior.is_empty() {
        buckets.insert(format!("feedbackEvaluation_{prior}"), change(prior));
    }
    let mut pending = vec![
        entry(viewer, None, buckets),
        entry(
            provider,
            None,
            doc! {"feedbackEvaluation_received":change("feedbacked")},
        ),
    ];
    for uid in &ids {
        pending.push(entry(uid, Some(GROUP), doc! {"feedback":change("pending")}));
    }
    doc! {"revision":revision,"status":status,"reviewerProfileIds":ids,"pending":pending}
}

async fn finish(db: &Database, mut row: Document) -> DbResult<Option<Document>> {
    if row.get_document("counterState").is_err() {
        let viewer = text(&row, "viewerAccountId");
        let provider = text(&row, "providerAccountId");
        let ids = reviewer_profiles(db, viewer).await?;
        let id = text(&row, "_id");
        let state = counter_state(
            id,
            viewer,
            provider,
            text(&row, "status"),
            &Document::new(),
            ids,
        );
        let collection = db.collection::<Document>(EVALUATIONS);
        let updated = collection
            .find_one_and_update(
                doc! {"_id":id,"status":row.get("status"),"counterState":null},
                doc! {"$set":{"counterState":state}},
            )
            .return_document(ReturnDocument::After)
            .await?;
        row = if let Some(row) = updated {
            row
        } else if let Some(row) = collection.find_one(doc! {"_id":id}).await? {
            row
        } else {
            return Ok(None);
        };
    }
    finish_changes(db, EVALUATIONS, &row, "counterState").await?;
    Ok(Some(row))
}

fn submission(cmd: Command) -> Result<Document, StatusCode> {
    let bad = StatusCode::BAD_REQUEST;
    let criteria = cmd.criteria.ok_or(bad)?;
    let comment = cmd.comment.ok_or(bad)?;
    if criteria.len() != CRITERIA.len() || comment.encode_utf16().count() > 160 {
        return Err(bad);
    }
    let mut sum = 0.0;
    let mut scores = Document::new();
    for k in CRITERIA {
        let n = *criteria.get(k).ok_or(bad)?;
        if !(1.0..=10.0).contains(&n) || n.fract() != 0.0 {
            return Err(bad);
        }
        sum += n;
        scores.insert(k, n);
    }
    Ok(
        doc! {"criteria":scores,"average":sum/CRITERIA.len() as f64,"comment":comment.trim(),"submittedAtIso":iso(OffsetDateTime::now_utc())},
    )
}

pub async fn action(
    db: &Database,
    actor: &str,
    id: &str,
    cmd: Command,
    outbox: &impl NotificationDelivery,
) -> Result<(), StatusCode> {
    let collection = db.collection::<Document>(EVALUATIONS);
    let mut filter = doc! {"_id":id,"viewerAccountId":actor,"baseGroupId":GROUP};
    let row = collection
        .find_one(filter.clone())
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let row = finish(db, row)
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let status = text(&row, "status");
    let (next, mut fields) = match (cmd.action.as_deref(), status) {
        (Some("submit"), "pending") => ("feedbacked", submission(cmd)?),
        (Some("remove"), "pending") => ("removed", Document::new()),
        (Some("restore"), "removed") => ("pending", Document::new()),
        _ => return Err(StatusCode::CONFLICT),
    };
    let provider = text(&row, "providerAccountId");
    let previous = row.get_document("counterState").map_err(|_| STORAGE)?;
    filter.insert("status", status);
    filter.insert("counterState.revision", previous.get("revision"));
    fields.insert("status", next);
    fields.insert(
        "counterState",
        counter_state(
            id,
            actor,
            provider,
            next,
            previous,
            profile_strings(previous, "reviewerProfileIds"),
        ),
    );
    let saved = collection
        .find_one_and_update(filter, doc! {"$set":fields})
        .return_document(ReturnDocument::After)
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::CONFLICT)?;
    finish(db, saved).await.map_err(|_| STORAGE)?;
    if next == "feedbacked" {
        let recipients = reviewer_profiles(db, provider).await.map_err(|_| STORAGE)?;
        notify_once(
            outbox,
            id,
            "feedback-evaluation-submitted",
            recipients,
            text(&row, "caseTitle"),
            text(&row, "caseId"),
        )
        .await?;
    }
    Ok(())
}

async fn notify_once(
    outbox: &impl NotificationDelivery,
    id: &str,
    kind: &str,
    recipients: Vec<String>,
    title: &str,
    case_id: &str,
) -> Result<(), StatusCode> {
    if recipients.is_empty() {
        return Ok(());
    }
    let payload = BTreeMap::from([
        ("workspaceGroupId".into(), GROUP.into()),
        ("caseId".into(), case_id.into()),
        (
            "notification_message_key".into(),
            format!("notification.kind.{kind}.message"),
        ),
    ]);
    outbox
        .enqueue_once(
            &format!("{kind}:{id}"),
            &NotificationIntent {
                r#type: kind.into(),
                entity_type: "feedback-evaluation".into(),
                entity_id: id.into(),
                recipient_scope: "participant".into(),
                recipient_user_ids: recipients,
                title: title.into(),
                body: title.into(),
                click_url: format!("/game?feedback=true&workspaceGroupId={GROUP}"),
                tag: format!("feedback-evaluation:{id}"),
                payload,
                ..Default::default()
            },
        )
        .await
        .map_err(|_| STORAGE)?;
    Ok(())
}

pub fn watch(stream: &Changes, db: Database) {
    stream.watch(Subscription {
        name: "FeedbackEvaluationCounters",
        collections: vec![EVALUATIONS],
        fields: vec!["counterState"],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let db = db.clone();
            Box::pin(async move { recover(&db).await })
        }),
    });
}

async fn recover(db: &Database) -> DbResult<Option<Instant>> {
    let collection = db.collection::<Document>(EVALUATIONS);
    let filter = doc! {"baseGroupId":GROUP,"$or":[{"counterState":null},{"counterState.pending.0":{"$exists":true}}]};
    let mut rows = collection.find(filter.clone()).limit(20).await?;
    while let Some(row) = rows.try_next().await? {
        finish(db, row).await?;
    }
    Ok(collection
        .find_one(filter)
        .projection(doc! {"_id":1})
        .await?
        .map(|_| Instant::now() + Duration::from_secs(10)))
}

#[derive(Default)]
pub(super) struct Window {
    pub items: Vec<serde_json::Value>,
    pub counts: BTreeMap<String, i64>,
    pub total: i64,
}

// Use the remaining space after events. The evaluation counts are owned by
// the account and do not replace the active profile's event feedback counts.
pub(super) async fn window(
    db: &Database,
    profile: &Document,
    campaign: &str,
    filter: &str,
    offset: u64,
    size: usize,
) -> Result<Window, StatusCode> {
    use crate::domain::community::service::service_offerings::visible_metadata;
    use myscoutee_base::domain::accounts::count;
    use std::collections::{HashMap, HashSet};
    let group = text(profile, "workspaceGroupId");
    if !campaign.trim().is_empty() || group.is_empty() || group == BASE_IDS[0] {
        return Ok(Window::default());
    }
    if group != GROUP
        && db
            .collection::<Document>("communityGroups")
            .find_one(doc! {"_id":group,"groupType":"community"})
            .projection(doc! {"_id":1})
            .await
            .map_err(|_| STORAGE)?
            .is_none()
    {
        return Ok(Window::default());
    }
    let account = actor(db, profile).await?;
    let bucket = if filter == "own-events" {
        "received"
    } else {
        filter
    };
    let scope = if bucket == "received" {
        doc! {"baseGroupId":GROUP,"providerAccountId":account,"status":"feedbacked"}
    } else {
        doc! {"baseGroupId":GROUP,"viewerAccountId":account,"status":bucket}
    };
    let rows: Vec<Document> = if size == 0 {
        vec![]
    } else {
        db.collection::<Document>(EVALUATIONS)
            .find(scope)
            .sort(doc! {"createdAtIso":-1,"_id":1})
            .skip(offset)
            .limit(size as i64)
            .projection(doc! {"counterState":0})
            .await
            .map_err(|_| STORAGE)?
            .try_collect()
            .await
            .map_err(|_| STORAGE)?
    };
    let mut ids = HashSet::from([account]);
    let mut services = HashSet::new();
    for row in &rows {
        ids.insert(text(row, "viewerAccountId"));
        ids.insert(text(row, "providerAccountId"));
        let service = text(row, "serviceId");
        if !service.is_empty() {
            services.insert(service.to_owned());
        }
    }
    let mut users = db
        .collection::<Document>("users")
        .find(doc! {"userId":{"$in":ids.into_iter().collect::<Vec<_>>()}})
        .projection(doc! {"userId":1,"name":1,"menuCounters":1})
        .await
        .map_err(|_| STORAGE)?;
    let mut names = HashMap::new();
    let mut menu = Document::new();
    while let Some(u) = users.try_next().await.map_err(|_| STORAGE)? {
        let uid = text(&u, "userId");
        names.insert(
            uid.to_owned(),
            u.get_str("name").unwrap_or_default().to_owned(),
        );
        if uid == account
            && let Ok(c) = u.get_document("menuCounters")
        {
            menu = c.clone();
        }
    }
    let mut window = Window::default();
    for key in ["pending", "feedbacked", "removed", "received"] {
        window.counts.insert(
            key.to_owned(),
            count(&menu, &format!("feedbackEvaluation_{key}")),
        );
    }
    window.total = window.counts.get(bucket).copied().unwrap_or_default();
    let offers = visible_metadata(db, account, services)
        .await
        .map_err(|_| STORAGE)?;
    for row in rows {
        let mut data = json!({"id":text(&row,"_id")});
        for key in [
            "baseGroupId",
            "caseId",
            "caseTitle",
            "serviceId",
            "providerAccountId",
            "viewerAccountId",
            "status",
            "criteria",
            "average",
            "comment",
            "createdAtIso",
            "submittedAtIso",
        ] {
            data[key] = json!(row.get(key));
        }
        let offer = offers.get(text(&row, "serviceId"));
        let title = offer.and_then(|d| d.get_str("title").ok());
        let image = offer
            .and_then(|d| d.get_array("imageUrls").ok())
            .and_then(|a| a.first())
            .and_then(Bson::as_str);
        let name = |key| {
            names
                .get(text(&row, key))
                .map(String::as_str)
                .unwrap_or_default()
        };
        window.items.push(json!({"feedback":data,"providerName":name("providerAccountId"),"reviewerName":name("viewerAccountId"),"serviceTitle":title,"serviceImageUrl":image}));
    }
    Ok(window)
}

// Evaluate membership as it stood at closure. A chat invitation on its own
// does not make a support provider a reviewer.
pub async fn prepare_snapshot(
    db: &Database,
    snapshot: &str,
    outbox: &impl NotificationDelivery,
) -> Result<i32, StatusCode> {
    use crate::domain::community::service::case_participants::participation;
    use myscoutee_base::common::name_uuid;
    use std::collections::{HashMap, HashSet};
    let closed: Document = serde_json::from_str(snapshot).map_err(|_| StatusCode::BAD_REQUEST)?;
    let case_id = text(&closed, "id");
    if case_id.is_empty() || text(&closed, "baseGroupId") != GROUP {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut active = HashSet::new();
    let mut reviewers = vec![];
    for id in profile_strings(&closed, "participantAccountIds") {
        let (accepted, regular) = participation(&closed, &id);
        if accepted {
            active.insert(id.clone());
        }
        if regular {
            reviewers.push(id);
        }
    }
    if reviewers.is_empty() {
        return Ok(0);
    }
    let mut users = db
        .collection::<Document>("users")
        .find(doc! {"workspaceGroupId":GROUP,"accountUserId":{"$in":&reviewers}})
        .projection(doc! {"accountUserId":1,"userId":1})
        .await
        .map_err(|_| STORAGE)?;
    let mut profiles: HashMap<String, Vec<String>> = HashMap::new();
    while let Some(row) = users.try_next().await.map_err(|_| STORAGE)? {
        profiles
            .entry(text(&row, "accountUserId").into())
            .or_default()
            .push(text(&row, "userId").to_owned());
    }
    let c = db.collection::<Document>(EVALUATIONS);
    let title = text(&closed, "title");
    let mut count = 0;
    for entry in closed
        .get_array("support")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
    {
        let provider = text(entry, "accountId");
        if text(entry, "status") != "accepted" || !active.contains(provider) {
            continue;
        }
        for viewer in &reviewers {
            if viewer == provider {
                continue;
            }
            let id = name_uuid(&format!("{case_id}\0{provider}\0{viewer}"));
            let ids = profiles.get(viewer).cloned().unwrap_or_default();
            let state = counter_state(
                &id,
                viewer,
                provider,
                "pending",
                &Document::new(),
                ids.clone(),
            );
            let fields = doc! {"baseGroupId":GROUP,"caseId":case_id,"caseTitle":title,"serviceId":entry.get("serviceId"),"providerAccountId":provider,"viewerAccountId":viewer,"status":"pending","criteria":{},"comment":"","createdAtIso":text(&closed,"updatedAtIso"),"counterState":state};
            let filter = doc! {"_id":&id};
            let result = c
                .update_one(filter.clone(), doc! {"$setOnInsert":fields})
                .upsert(true)
                .await
                .map_err(|_| STORAGE)?;
            if result.upserted_id.is_some() {
                count += 1;
            }
            if let Some(row) = c.find_one(filter).await.map_err(|_| STORAGE)? {
                finish(db, row).await.map_err(|_| STORAGE)?;
            }
            notify_once(
                outbox,
                &id,
                "feedback-evaluation-ready",
                ids,
                title,
                case_id,
            )
            .await?;
        }
    }
    Ok(count)
}
