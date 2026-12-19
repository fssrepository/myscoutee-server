use crate::domain::{
    accounts::service::account_support_case_counter,
    administration::service::administrative_actor::Administrator,
    chat::service::chat_review,
    groups::{api::base_groups::BASE_IDS, service::group_directory::workspaces},
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::{bootstrap::Error, distinct_ids},
    domain::{
        accounts::{count, profile_strings},
        chat::mapper::chat::{nullable, text},
    },
};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Counts {
    reports_unresolved: usize,
    reports_resolved: usize,
    feedback_unresolved: usize,
    feedback_resolved: usize,
}

fn matches(filter: &str, resolved: bool) -> bool {
    match filter.trim().to_ascii_lowercase().as_str() {
        "resolved" | "read" | "solved" => resolved,
        "unresolved" | "new" | "open" => !resolved,
        _ => true,
    }
}

fn id(row: &Document) -> String {
    row.get_str("_id")
        .map(str::to_owned)
        .or_else(|_| row.get_object_id("_id").map(|v| v.to_hex()))
        .unwrap_or_default()
}

fn review_fields(row: &Document, fields: &str) -> Value {
    let mut value = json!({"id":id(row)});
    for k in fields.split_ascii_whitespace().chain([
        "createdDate",
        "resolvedAtIso",
        "resolvedByAdminUserId",
    ]) {
        value[k] = json!(row.get_str(k).ok());
    }
    value
}

fn image(u: &Document) -> Option<String> {
    profile_strings(u, "images").into_iter().next()
}
fn label<'a>(u: &'a Document, key: &str, fallback: &'a str) -> &'a str {
    nullable(text(u, key)).unwrap_or(fallback)
}

struct Reviews<'a> {
    db: &'a Database,
    profiles: HashMap<String, Document>,
    support: HashMap<String, Document>,
}

impl Reviews<'_> {
    async fn report(&self, row: &Document) -> Result<Value, Error> {
        let actor = text(row, "userId");
        let empty = Document::new();
        let profile = self.profiles.get(actor).unwrap_or(&empty);
        let (title, messages) = chat_review::reported(
            self.db,
            actor,
            text(row, "targetUserId"),
            text(row, "chatId"),
            text(row, "messageId"),
        )
        .await?;
        let mut out = review_fields(
            row,
            "targetUserId handle reason details eventId eventTitle eventStartAtIso memberEntryId sourceType sourceId sourceText chatId messageId assetId assetType warnedAtIso warnedByAdminUserId",
        );
        out["reporterUserId"] = json!(actor);
        out["reporterName"] = json!(label(profile, "name", "Reporter"));
        out["reporterImageUrl"] = json!(image(profile));
        out["chatTitle"] = json!(title);
        out["chatMessages"] = Value::Array(messages);
        Ok(out)
    }

    async fn reviewed_user(
        &self,
        user: &str,
        blocked: bool,
        rows: &[&Document],
    ) -> Result<Value, Error> {
        let empty = Document::new();
        let u = self.profiles.get(user).unwrap_or(&empty);
        let (name, status) = if blocked {
            ("Blocked user", "blocked")
        } else {
            ("Reported user", "public")
        };
        let mut reports = Vec::with_capacity(rows.len());
        for row in rows {
            reports.push(self.report(row).await?)
        }
        let chat = self.support.get(&format!("c-support-admin-{user}"));
        Ok(json!({
        "userId":user,"name":label(u,"name",name),"initials":label(u,"initials","??"),"gender":label(u,"gender","woman"),"city":text(u,"city"),"imageUrl":image(u),"profileStatus":label(u,"profileStatus",status),
        "reportCount":rows.len(),"lastReportedAtIso":rows.first().and_then(|d|d.get_str("createdDate").ok()),
        "hasSupportChat":chat.is_some(),"supportChatUnread":chat.map(|d|count(d,"unread")).unwrap_or_default(),
        "supportChatId":chat.map(|d|text(d,"id")),"reports":reports
        }))
    }

    fn feedback(&self, row: &Document) -> Value {
        let empty = Document::new();
        let user = self.profiles.get(text(row, "userId")).unwrap_or(&empty);
        let mut out = review_fields(row, "userId category subject details");
        out["userName"] = json!(label(user, "name", "User"));
        out["userImageUrl"] = json!(image(user));
        out
    }
}

pub async fn dashboard(
    db: &Database,
    actor: &Administrator,
    reports_status: &str,
    feedback_status: &str,
) -> Result<Value, Error> {
    let users = db.collection::<Document>("users");
    if users
        .find_one(doc! {"userId":&actor.user.id,"activities.chat.supportCases":{"$ne":null}})
        .projection(doc! {"_id":1})
        .await?
        .is_none()
    {
        account_support_case_counter::refresh(db).await?;
    }
    let reports: Vec<Document> = db
        .collection("userReports")
        .find(doc! {})
        .sort(doc! {"createdDate":-1})
        .await?
        .try_collect()
        .await?;
    let feedback: Vec<Document> = db
        .collection("userFeedback")
        .find(doc! {})
        .sort(doc! {"createdDate":-1})
        .await?
        .try_collect()
        .await?;
    let ids = distinct_ids(
        reports
            .iter()
            .flat_map(|d| [text(d, "userId"), text(d, "targetUserId")])
            .chain(feedback.iter().map(|d| text(d, "userId"))),
    );
    let filter = doc! {"$or":[{"userId":{"$in":ids}},{"profileStatus":"blocked"}]};
    let mut users=users.find(filter).projection(doc!{"userId":1,"name":1,"initials":1,"gender":1,"city":1,"images":1,"profileStatus":1,"workspaceGroupId":1}).await?;
    let mut view = Reviews {
        db,
        profiles: HashMap::new(),
        support: HashMap::new(),
    };
    let mut blocked = Vec::new();
    while let Some(u) = users.try_next().await? {
        let id = text(&u, "userId").to_owned();
        if text(&u, "profileStatus") == "blocked" {
            blocked.push(id.clone())
        }
        view.profiles.insert(id, u);
    }
    let keys = distinct_ids(view.profiles.values().map(|u| text(u, "workspaceGroupId")));
    let groups = workspaces(db, Some(&keys)).await?;
    let scope = |id: &str| {
        view.profiles
            .get(id)
            .and_then(|u| groups.get(text(u, "workspaceGroupId")))
            .and_then(|w| w.base_id.as_deref())
            .unwrap_or("main")
    };
    let selected = actor.group.as_deref().unwrap_or("main");
    let mut counts: HashMap<&str, Counts> = std::iter::once("main")
        .chain(BASE_IDS.iter().copied())
        .map(|g| (g, Counts::default()))
        .collect();
    let mut all: HashMap<&str, Vec<&Document>> = HashMap::new();
    let mut shown: HashMap<&str, Vec<&Document>> = HashMap::new();
    let mut targets = Vec::new();
    let mut items = Vec::new();
    for row in &reports {
        let group = scope(text(row, "userId"));
        let resolved = !text(row, "resolvedAtIso").is_empty();
        let tally = counts.entry(group).or_default();
        if resolved {
            tally.reports_resolved += 1
        } else {
            tally.reports_unresolved += 1
        }
        if group != selected {
            continue;
        }
        let target = text(row, "targetUserId");
        if target.is_empty() {
            continue;
        }
        all.entry(target).or_default().push(row);
        if matches(reports_status, resolved) {
            if !shown.contains_key(target) {
                targets.push(target)
            }
            shown.entry(target).or_default().push(row);
        }
    }
    for row in &feedback {
        let group = scope(text(row, "userId"));
        let resolved = !text(row, "resolvedAtIso").is_empty();
        let tally = counts.entry(group).or_default();
        if resolved {
            tally.feedback_resolved += 1
        } else {
            tally.feedback_unresolved += 1
        }
        if group == selected && matches(feedback_status, resolved) {
            items.push(view.feedback(row))
        }
    }
    blocked.retain(|id| scope(id) == selected);
    let chats: Vec<_> = targets
        .iter()
        .copied()
        .chain(blocked.iter().map(String::as_str))
        .map(|user| format!("c-support-admin-{user}"))
        .collect();
    if !chats.is_empty() {
        let mut rows = db
            .collection::<Document>("chats")
            .find(doc! {"id":{"$in":chats}})
            .projection(doc! {"ownerUserId":1,"id":1,"unread":1})
            .await?;
        while let Some(row) = rows.try_next().await? {
            let key = text(&row, "id");
            if !view.support.contains_key(key) || text(&row, "ownerUserId") == actor.user.id {
                view.support.insert(key.to_owned(), row);
            }
        }
    }
    let mut reported = Vec::new();
    for id in targets {
        reported.push(view.reviewed_user(id, false, &shown[id]).await?)
    }
    reported.sort_by(|a, b| {
        b["lastReportedAtIso"]
            .as_str()
            .cmp(&a["lastReportedAtIso"].as_str())
    });
    let mut blocked_users = Vec::new();
    for id in blocked {
        blocked_users.push(
            view.reviewed_user(
                &id,
                true,
                all.get(id.as_str()).map(Vec::as_slice).unwrap_or_default(),
            )
            .await?,
        )
    }
    Ok(
        json!({"activeAdmin":actor.user,"reportedUsers":reported,"blockedUsers":blocked_users,"feedback":items,
 "reviewCounts":counts.get(selected).unwrap_or(&Counts::default()),"reviewCountsByScope":counts}),
    )
}
