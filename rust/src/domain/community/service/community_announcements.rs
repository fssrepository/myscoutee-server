use super::{
    community_case_counter_work::{ANNOUNCEMENTS, Audience, text},
    community_case_items::{documents, fields},
    community_cases::case_page,
};
use crate::domain::groups::api::base_groups::BASE_IDS;
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    options::FindOptions,
};
use myscoutee_base::{
    common::{mongo_id, parse_exact_instant},
    domain::accounts::count,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const DENIED: StatusCode = StatusCode::FORBIDDEN;
const MISSING: StatusCode = StatusCode::NOT_FOUND;
const STATES: [&str; 3] = ["published", "draft", "trash"];
const CHOICES: [&str; 3] = ["yes", "no", "abstain"];
type Response<T> = Result<T, StatusCode>;

async fn audience(db: &Database, actor: &str, group: &str, admin_only: bool) -> Response<Audience> {
    if BASE_IDS.contains(&group) {
        return Err(MISSING);
    }
    let roster = Audience::load(db, group).await.map_err(|_| STORAGE)?;
    if !roster.active {
        return Err(MISSING);
    }
    if admin_only && !roster.admins.iter().any(|a| a == actor) {
        return Err(DENIED);
    }
    if !roster.member(actor) {
        return Err(MISSING);
    }
    Ok(roster)
}
async fn visible(db: &Database, actor: &str, id: &str) -> Response<(Document, Audience)> {
    let row = db
        .collection::<Document>(ANNOUNCEMENTS)
        .find_one(doc! {"_id":mongo_id::value(id)})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(MISSING)?;
    let roster = audience(db, actor, text(&row, "communityId"), false).await?;
    if text(&row, "status") != "published" && !roster.admins.iter().any(|a| a == actor) {
        return Err(MISSING);
    }
    Ok((row, roster))
}
struct View<'a> {
    actor: &'a str,
    manager: bool,
    voters: HashSet<&'a str>,
    counts: HashMap<String, i64>,
    votes: i64,
}
impl<'a> View<'a> {
    async fn load(db: &Database, actor: &'a str, roster: &'a Audience) -> Response<Self> {
        let manager = roster.admins.iter().any(|id| id == actor);
        let voters = roster
            .accepted
            .iter()
            .filter(|v| v.get_bool("votingEligible") == Ok(true))
            .map(|m| text(m, "userId"))
            .collect();
        let user = db
            .collection::<Document>("users")
            .find_one(doc! {"workspaceGroupId":&roster.id,"accountUserId":actor})
            .projection(doc! {"menuCounters":1})
            .await
            .map_err(|_| STORAGE)?
            .unwrap_or_default();
        let empty = Document::new();
        let menu = user.get_document("menuCounters").unwrap_or(&empty);
        let mut counts = HashMap::new();
        for status in STATES {
            for kind in ["votes", "notices"] {
                let key = format!("announcement_{status}_{kind}");
                let n = count(menu, &key);
                counts.insert(key, n);
            }
        }
        Ok(Self {
            actor,
            manager,
            voters,
            counts,
            votes: count(menu, "votes"),
        })
    }
    fn item(&self, row: &Document) -> Value {
        let mut item = fields(
            row,
            "id communityId authorAccountId title body status voting deadlineIso publishedAtIso createdAtIso updatedAtIso version",
        );
        item["attachments"] = Value::Array(
            documents(row, "attachments")
                .map(|a| fields(a, "name url mimeType sizeBytes"))
                .collect(),
        );
        let mut results = HashMap::from(CHOICES.map(|c| (c, 0)));
        let mut extra = HashSet::new();
        let mut own = None;
        let mut cast = 0;
        for ballot in documents(row, "ballots") {
            let voter = text(ballot, "voterAccountId");
            let choice = text(ballot, "choice");
            if !self.voters.contains(voter) {
                extra.insert(voter);
            }
            if self.actor == voter && own.is_none() {
                own = Some(choice)
            }
            *results.entry(choice).or_default() += 1;
            cast += 1;
        }
        let closed = !matches!(row.get("closedAtIso"), None | Some(Bson::Null))
            || row.get_bool("voting") == Ok(true)
                && parse_exact_instant(text(row, "deadlineIso"))
                    .is_some_and(|t| t <= OffsetDateTime::now_utc());
        item["closed"] = json!(closed);
        item["canVote"] = json!(self.voters.contains(self.actor));
        item["canManage"] = json!(self.manager);
        item["myBallot"] = json!(own);
        item["results"] = json!(results);
        item["eligibleMembers"] = json!(self.voters.len() + extra.len());
        item["castVotes"] = json!(cast);
        item["votesCount"] = json!(self.votes);
        item["menuCounters"] = json!(self.counts);
        item
    }
}

pub async fn detail(db: &Database, actor: &str, id: &str) -> Response<Value> {
    let (row, roster) = visible(db, actor, id).await?;
    Ok(View::load(db, actor, &roster).await?.item(&row))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Query {
    #[serde(rename = "userId")]
    pub(crate) _user_id: String,
    pub(crate) community_id: String,
    pub(crate) status: Option<String>,
    pub(crate) page_size: Option<String>,
    pub(crate) cursor: Option<String>,
    pub(crate) voting: Option<String>,
}
pub async fn page(db: &Database, actor: &str, q: Query) -> Response<Value> {
    let roster = audience(db, actor, &q.community_id, false).await?;
    let status = q
        .status
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("published");
    if !STATES.contains(&status) {
        return Err(BAD);
    }
    if status != "published" && !roster.admins.iter().any(|a| a == actor) {
        return Err(DENIED);
    }
    let (page, limit) = case_page(q.cursor.as_deref(), q.page_size.as_deref())?;
    let voting = match q
        .voting
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "" => None,
        "true" | "on" | "yes" | "1" => Some(true),
        "false" | "off" | "no" | "0" => Some(false),
        _ => return Err(BAD),
    };
    let mut filter = doc! {"communityId":q.community_id,"status":status};
    if let Some(v) = voting {
        filter.insert("voting", v);
    }
    let mut opts = FindOptions::default();
    opts.sort = Some(doc! {"publishedAtIso":-1,"createdAtIso":-1,"_id":1});
    opts.limit = Some(limit);
    if page > 0 {
        opts.skip = Some((page * limit) as u64);
    }
    let rows: Vec<Document> = db
        .collection::<Document>(ANNOUNCEMENTS)
        .find(filter)
        .with_options(opts)
        .await
        .map_err(|_| STORAGE)?
        .try_collect()
        .await
        .map_err(|_| STORAGE)?;
    let view = View::load(db, actor, &roster).await?;
    let mut total = 0;
    if voting != Some(false) {
        total += view.counts[&format!("announcement_{status}_votes")];
    }
    if voting != Some(true) {
        total += view.counts[&format!("announcement_{status}_notices")];
    }
    let next = ((page + 1) * limit < total).then(|| (page + 1).to_string());
    let items = rows.iter().map(|r| view.item(r)).collect::<Vec<_>>();
    Ok(json!({"items":items,"total":total,"nextCursor":next}))
}

use super::{
    community_access::document_id,
    community_case_counter_work::{sync_contributions, version},
    community_scheduled_tasks::task_date,
};
use crate::domain::media::api::document_attachments::DocumentAttachment;
use mongodb::{bson, options::ReturnDocument};
use myscoutee_base::domain::notifications::{NotificationDelivery, NotificationIntent};
use uuid::Uuid;
const CONFLICT: StatusCode = StatusCode::CONFLICT;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Save {
    id: Option<String>,
    community_id: String,
    title: String,
    body: String,
    attachments: Option<Vec<DocumentAttachment>>,
    #[serde(default)]
    voting: bool,
    deadline_iso: Option<String>,
    version: Option<i64>,
}
#[derive(Deserialize)]
pub struct Command {
    pub(crate) action: String,
    pub(crate) choice: Option<String>,
}

async fn update(
    db: &Database,
    row: &Document,
    mut filter: Document,
    mut update: Document,
    roster: &Audience,
) -> Response<Document> {
    filter.insert("_id", mongo_id::value(&document_id(row)));
    filter.insert("version", version(row));
    update.insert("$inc", doc! {"version":1_i64});
    let saved = db
        .collection::<Document>(ANNOUNCEMENTS)
        .find_one_and_update(filter, update)
        .return_document(ReturnDocument::After)
        .await
        .map_err(|_| STORAGE)?
        .ok_or(CONFLICT)?;
    sync_contributions(db, ANNOUNCEMENTS, saved.clone(), Some(roster))
        .await
        .map_err(|_| STORAGE)?;
    Ok(saved)
}

pub async fn save(
    db: &Database,
    actor: &str,
    profile: &str,
    r: Save,
    outbox: &impl NotificationDelivery,
) -> Response<Value> {
    let roster = audience(db, actor, &r.community_id, true).await?;
    let title = r.title.trim();
    let files = r.attachments.unwrap_or_default();
    if title.is_empty()
        || title.encode_utf16().count() > 160
        || r.body.encode_utf16().count() > 12000
        || files.len() > 10
    {
        return Err(BAD);
    }
    let mut old = Document::new();
    if let Some(id) = &r.id {
        old = visible(db, actor, id).await?.0;
        if text(&old, "communityId") != r.community_id || text(&old, "status") == "trash" {
            return Err(BAD);
        }
        if version(&old) != r.version || !r.voting && documents(&old, "ballots").next().is_some() {
            return Err(CONFLICT);
        }
    }
    let now = task_date(OffsetDateTime::now_utc());
    let deadline = if r.voting {
        Some(task_date(
            r.deadline_iso
                .as_deref()
                .and_then(parse_exact_instant)
                .ok_or(BAD)?,
        ))
    } else {
        None
    };
    let reopened = text(&old, "status") == "published"
        && deadline
            .as_ref()
            .is_some_and(|s| s > &now && s != text(&old, "deadlineIso"));
    let existing: Vec<DocumentAttachment> = documents(&old, "attachments")
        .map(|v| bson::from_document(v.clone()))
        .collect::<Result<_, _>>()
        .map_err(|_| STORAGE)?;
    if files.iter().any(|f| !f.valid(&[actor, profile], &existing)) {
        return Err(BAD);
    }
    let mut fields = doc! {"title":title,"body":r.body.trim(),"voting":r.voting,"deadlineIso":deadline,"updatedAtIso":&now,"attachments":bson::to_bson(&files).map_err(|_|STORAGE)?};
    let row = if r.id.is_none() {
        fields.extend(doc!{"_id":Uuid::new_v4().to_string(),"authorAccountId":actor,"communityId":r.community_id,"status":"draft","ballots":[],"createdAtIso":now,"version":0_i64});
        db.collection::<Document>(ANNOUNCEMENTS)
            .insert_one(&fields)
            .await
            .map_err(|_| STORAGE)?;
        sync_contributions(db, ANNOUNCEMENTS, fields.clone(), Some(&roster))
            .await
            .map_err(|_| STORAGE)?;
        fields
    } else {
        if reopened {
            fields.insert("closedAtIso", Bson::Null);
            fields.insert("closureNotifiedAtIso", Bson::Null);
        }
        let removed = existing
            .into_iter()
            .filter(|prev| !files.iter().any(|f| prev.url == f.url))
            .map(|prev| prev.url)
            .collect::<Vec<_>>();
        let mut changes = Document::new();
        if !removed.is_empty() {
            fields.insert("documentCleanupPending", true);
            changes.insert(
                "$addToSet",
                doc! {"pendingDocumentDeletes":{"$each":removed}},
            );
        }
        changes.insert("$set", fields);
        update(db, &old, Document::new(), changes, &roster).await?
    };
    if text(&row, "status") == "published" {
        let action = if reopened { "reopened" } else { "updated" };
        notify_members(
            db,
            outbox,
            &roster,
            &row,
            actor,
            action,
            &version(&row).ok_or(STORAGE)?.to_string(),
        )
        .await?;
    }
    Ok(View::load(db, actor, &roster).await?.item(&row))
}
pub async fn action(
    db: &Database,
    actor: &str,
    id: &str,
    q: Command,
    outbox: &impl NotificationDelivery,
) -> Response<Value> {
    let (old, roster) = visible(db, actor, id).await?;
    let now = task_date(OffsetDateTime::now_utc());
    let published = text(&old, "status") == "published";
    let voting = old.get_bool("voting") == Ok(true);
    let row = if q.action == "vote" {
        let choice = q.choice.as_deref().ok_or(CONFLICT)?;
        if !published
            || !voting
            || !matches!(old.get("closedAtIso"), None | Some(Bson::Null))
            || !CHOICES.contains(&choice)
            || documents(&old, "ballots").any(|b| text(b, "voterAccountId") == actor)
        {
            return Err(CONFLICT);
        }
        if !roster
            .accepted
            .iter()
            .any(|m| text(m, "userId") == actor && m.get_bool("votingEligible") == Ok(true))
        {
            return Err(DENIED);
        }
        let filter = doc! {"status":"published","voting":true,"closedAtIso":null,"deadlineIso":{"$gt":&now},"ballots.voterAccountId":{"$ne":actor}};
        let ballot = doc! {"voterAccountId":actor,"choice":choice,"castAtIso":&now};
        let saved = update(
            db,
            &old,
            filter,
            doc! {"$push":{"ballots":ballot},"$set":{"updatedAtIso":now}},
            &roster,
        )
        .await?;
        notify_members(db, outbox, &roster, &saved, actor, "voted", actor).await?;
        saved
    } else {
        if !roster.admins.iter().any(|a| a == actor) {
            return Err(DENIED);
        }
        if q.action == "close" {
            if !published || !voting {
                return Err(BAD);
            }
            close(db, outbox, &roster, old, actor, &now).await?
        } else {
            let next = match q.action.as_str() {
                "publish" => "published",
                "unpublish" | "restore" => "draft",
                "trash" => "trash",
                _ => return Err(BAD),
            };
            let mut fields = doc! {"status":next,"updatedAtIso":&now};
            if next == "published" && matches!(old.get("publishedAtIso"), None | Some(Bson::Null)) {
                fields.insert("publishedAtIso", now);
            }
            let saved = update(db, &old, Document::new(), doc! {"$set":fields}, &roster).await?;
            if next == "published" || published {
                notify_members(
                    db,
                    outbox,
                    &roster,
                    &saved,
                    actor,
                    &q.action,
                    &version(&saved).ok_or(STORAGE)?.to_string(),
                )
                .await?;
            }
            saved
        }
    };
    Ok(View::load(db, actor, &roster).await?.item(&row))
}
pub(super) async fn close(
    db: &Database,
    outbox: &impl NotificationDelivery,
    roster: &Audience,
    mut row: Document,
    actor: &str,
    now: &str,
) -> Response<Document> {
    if matches!(row.get("closedAtIso"), None | Some(Bson::Null)) {
        row = update(
            db,
            &row,
            doc! {"status":"published","closedAtIso":null},
            doc! {"$set":{"closedAtIso":now,"updatedAtIso":now}},
            roster,
        )
        .await?;
    }
    if matches!(row.get("closureNotifiedAtIso"), None | Some(Bson::Null)) {
        let closed = text(&row, "closedAtIso");
        notify_members(db, outbox, roster, &row, actor, "closed", closed).await?;
        let filter = doc! {"_id":mongo_id::value(&document_id(&row)),"closedAtIso":closed,"closureNotifiedAtIso":null};
        db.collection::<Document>(ANNOUNCEMENTS)
            .update_one(
                filter,
                doc! {"$set":{"closureNotifiedAtIso":task_date(OffsetDateTime::now_utc())}},
            )
            .await
            .map_err(|_| STORAGE)?;
    }
    Ok(row)
}
async fn notify_members(
    db: &Database,
    outbox: &impl NotificationDelivery,
    roster: &Audience,
    row: &Document,
    actor: &str,
    action: &str,
    occurrence: &str,
) -> Response<()> {
    let ids = roster
        .accepted
        .iter()
        .filter(|m| text(m, "userId") != actor && (action != "voted" || text(m, "role") == "Admin"))
        .map(|m| text(m, "userId"))
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return Ok(());
    }
    let mut users = db
        .collection::<Document>("users")
        .find(doc! {"workspaceGroupId":&roster.id,"accountUserId":{"$in":ids}})
        .projection(doc! {"userId":1})
        .await
        .map_err(|_| STORAGE)?;
    let mut recipients = Vec::new();
    while let Some(p) = users.try_next().await.map_err(|_| STORAGE)? {
        recipients.push(text(&p, "userId").to_owned());
    }
    if recipients.is_empty() {
        return Ok(());
    }
    let id = document_id(row);
    let kind = format!("announcement-{action}");
    let title = text(row, "title");
    let payload = std::collections::BTreeMap::from([
        ("workspaceGroupId".into(), roster.id.clone()),
        ("announcementId".into(), id.clone()),
        (
            "notification_message_key".into(),
            format!("notification.kind.{kind}.message"),
        ),
    ]);
    outbox
        .enqueue_once(
            &format!("{kind}:{id}:{occurrence}"),
            &NotificationIntent {
                r#type: kind,
                entity_type: "announcement".into(),
                entity_id: id.clone(),
                recipient_scope: "community-members".into(),
                recipient_user_ids: recipients,
                title: title.into(),
                body: title.into(),
                click_url: format!("/game?announcementId={id}"),
                badge_url: "/assets/logo/heart.webp".into(),
                tag: format!("announcement:{id}"),
                payload,
                created_user: actor.into(),
                ..Default::default()
            },
        )
        .await
        .map_err(|_| STORAGE)?;
    Ok(())
}
