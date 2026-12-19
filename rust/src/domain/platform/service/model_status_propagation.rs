use crate::common::delivery::lifecycle::next_version;
use futures_util::TryStreamExt;
use mongodb::{
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{distinct_ids, parse_exact_instant},
    domain::notifications::{NotificationIntent, Outbox},
};
use std::collections::{BTreeMap, HashMap};
use time::OffsetDateTime;

pub struct ModelStatus<'a> {
    pub outbox: &'a Outbox<'a>,
    pub labels: &'a HashMap<String, String>,
}
#[derive(Default)]
pub struct StatusTargets {
    pub events: BTreeMap<String, StatusDependent>,
    pub assets: BTreeMap<String, StatusDependent>,
    pub conflict: bool,
}
#[derive(Default)]
pub struct StatusDependent {
    pub actor: String,
    pub group: Option<String>,
    space: String,
    owner: String,
    admin: bool,
}
impl StatusTargets {
    fn link(&mut self, kind: &str, id: &str, actor: &str, admin: bool) -> &mut StatusDependent {
        let items = if kind == "event" {
            &mut self.events
        } else {
            &mut self.assets
        };
        let v = items.entry(id.into()).or_insert_with(|| StatusDependent {
            actor: actor.into(),
            ..Default::default()
        });
        v.admin |= admin;
        v
    }
    // Resolve each shared workspace once. Older records inherit the owner's workspace.
    async fn route(&mut self, db: &mongodb::Database) -> Result<()> {
        let mut targets: Vec<_> = self
            .events
            .values_mut()
            .chain(self.assets.values_mut())
            .collect();
        let owners = distinct_ids(
            targets
                .iter()
                .filter(|v| v.space.is_empty())
                .map(|v| v.owner.as_str()),
        );
        if !owners.is_empty() {
            let mut rows = db
                .collection::<Document>("users")
                .find(doc! {"userId":{"$in":owners}})
                .projection(doc! {"userId":1,"workspaceGroupId":1})
                .await?;
            let mut work = HashMap::new();
            while let Some(r) = rows.try_next().await? {
                work.insert(
                    text(&r, "userId").to_owned(),
                    text(&r, "workspaceGroupId").to_owned(),
                );
            }
            for v in &mut targets {
                if v.space.is_empty()
                    && let Some(s) = work.get(&v.owner)
                {
                    v.space = s.clone();
                }
            }
        }
        let spaces = distinct_ids(targets.iter().map(|v| v.space.as_str()));
        if spaces.is_empty() {
            return Ok(());
        }
        let groups =
            crate::domain::groups::service::group_directory::workspaces(db, Some(&spaces)).await?;
        for v in targets {
            v.group = groups.get(&v.space).and_then(|g| g.base_id.clone());
        }
        Ok(())
    }
}
#[derive(Default)]
struct Responsibility {
    admins: Vec<String>,
    members: Vec<String>,
}
fn text<'a>(r: &'a Document, k: &str) -> &'a str {
    r.get_str(k).unwrap_or_default().trim()
}
fn suppressed(r: &Document) -> &'static str {
    let (p, s) = (text(r, "profileStatus"), text(r, "status"));
    if p == "deleted" || s.eq_ignore_ascii_case("D") {
        "D"
    } else if p == "blocked" || s.eq_ignore_ascii_case("B") {
        "B"
    } else if p == "inactive" || s.eq_ignore_ascii_case("I") {
        "I"
    } else {
        ""
    }
}
fn admin_role(kind: &str, role: &str) -> bool {
    role == "Admin" || kind == "asset" && role == "Manager"
}
fn admin_ids(r: &Document) -> Vec<String> {
    distinct_ids(
        std::iter::once(text(r, "creatorUserId")).chain(
            r.get_array("admins")
                .into_iter()
                .flatten()
                .filter_map(Bson::as_str),
        ),
    )
}
fn ongoing(row: &Document) -> bool {
    ["endAtIso", "startAtIso"]
        .iter()
        .find_map(|k| parse_exact_instant(text(row, k)))
        .is_none_or(|t| t >= OffsetDateTime::now_utc())
}
fn count(row: &Document, key: &str) -> i64 {
    row.get_i64(key)
        .or_else(|_| row.get_i32(key).map(i64::from))
        .unwrap_or_default()
}

impl ModelStatus<'_> {
    pub async fn apply(&self, ids: &[String]) -> Result<StatusTargets> {
        let mut out = StatusTargets::default();
        if ids.is_empty() {
            return Ok(out);
        }
        let mut members=self.outbox.db.collection::<Document>("activityMembers").find(doc!{"userId":{"$in":ids},"status":"accepted","ownerType":{"$in":["event","asset"]}}).projection(doc!{"ownerType":1,"ownerId":1,"userId":1,"role":1}).await?;
        while let Some(p) = members.try_next().await? {
            let (kind, id) = (text(&p, "ownerType"), text(&p, "ownerId"));
            let admin = admin_role(kind, text(&p, "role"));
            if !id.is_empty() && (kind == "event" || admin) {
                out.link(kind, id, text(&p, "userId"), admin);
            }
        }
        for kind in ["event", "asset"] {
            let targets = if kind == "event" {
                &out.events
            } else {
                &out.assets
            };
            let ids_in: Vec<_> = targets.keys().cloned().collect();
            self.apply_owned(kind, ids, &ids_in, &mut out).await?;
        }
        out.route(self.outbox.db).await?;
        Ok(out)
    }

    async fn apply_owned(
        &self,
        kind: &str,
        ids: &[String],
        managed: &[String],
        out: &mut StatusTargets,
    ) -> Result<()> {
        let db = self.outbox.db;
        let (key, owner) = if kind == "event" {
            ("sourceId", "creatorUserId")
        } else {
            ("assetId", "ownerUserId")
        };
        let mut cases = vec![doc! {owner:{"$in":ids}}];
        if kind == "event" {
            cases.push(doc! {"admins":{"$in":ids}});
        }
        if !managed.is_empty() {
            cases.push(doc! {key:{"$in":managed}});
        }
        let mut projection = doc! {key:1,owner:1,"workspaceGroupId":1,"updatedDate":1,"updatedUser":1,"version":1,"status":1,"statusBeforeSuppression":1,"moderationStatus":1,"title":1,"imageUrl":1};
        if kind == "event" {
            projection.extend(
                doc! {"admins":1,"startAtIso":1,"endAtIso":1,"capacityTotal":1,"acceptedMembers":1},
            );
        } else {
            projection.extend(doc! {"ownerReleasedAtIso":1,"requests.userId":1});
        }
        let rows: Vec<Document> = db
            .collection::<Document>(&format!("{kind}s"))
            .find(doc! {"$or":cases})
            .projection(projection)
            .await?
            .try_collect()
            .await?;
        let mut roles = HashMap::<String, Responsibility>::new();
        for r in &rows {
            let id = text(r, key);
            if id.is_empty() {
                continue;
            }
            let uid = text(r, owner);
            let actor = if ids.iter().any(|u| u == uid) {
                Some(uid.to_owned())
            } else if kind == "event" && ongoing(r) {
                admin_ids(r).into_iter().find(|u| ids.contains(u))
            } else {
                None
            };
            let Some(dependency) = (if let Some(actor) = actor {
                Some(out.link(kind, id, &actor, true))
            } else if kind == "event" {
                out.events.get_mut(id)
            } else {
                out.assets.get_mut(id)
            }) else {
                continue;
            };
            dependency.space = text(r, "workspaceGroupId").into();
            dependency.owner = uid.into();
            if !dependency.admin
                || kind == "asset"
                    && (text(r, "status") == "T" || !text(r, "ownerReleasedAtIso").is_empty())
            {
                continue;
            }
            let v = roles.entry(id.into()).or_default();
            if kind == "event" {
                v.admins.extend(admin_ids(r));
            } else {
                v.admins.push(text(r, owner).into());
            }
        }
        if roles.is_empty() {
            return Ok(());
        }
        let objects: Vec<_> = roles.keys().cloned().collect();
        let mut members = db
            .collection::<Document>("activityMembers")
            .find(doc! {"ownerType":kind,"ownerId":{"$in":objects},"status":"accepted"})
            .projection(doc! {"ownerId":1,"userId":1,"role":1})
            .await?;
        while let Some(p) = members.try_next().await? {
            let Some(v) = roles.get_mut(text(&p, "ownerId")) else {
                continue;
            };
            let uid = text(&p, "userId");
            v.members.push(uid.into());
            if admin_role(kind, text(&p, "role")) {
                v.admins.push(uid.into());
            }
        }
        for v in roles.values_mut() {
            v.admins = distinct_ids(v.admins.iter().map(String::as_str));
        }
        let responsible = distinct_ids(
            roles
                .values()
                .flat_map(|v| v.admins.iter().map(String::as_str)),
        );
        let mut users = db
            .collection::<Document>("users")
            .find(doc! {"userId":{"$in":responsible}})
            .projection(doc! {"userId":1,"status":1,"profileStatus":1})
            .await?;
        let mut statuses = HashMap::new();
        while let Some(p) = users.try_next().await? {
            statuses.insert(text(&p, "userId").to_owned(), suppressed(&p));
        }
        for r in &rows {
            let id = text(r, key);
            let Some(v) = roles.get(id) else { continue };
            if kind == "event" && !ongoing(r) {
                continue;
            }
            if !self.apply_status(kind, id, r, v, &statuses).await? {
                out.conflict = true;
            }
        }
        Ok(())
    }

    async fn apply_status(
        &self,
        kind: &str,
        id: &str,
        row: &Document,
        v: &Responsibility,
        statuses: &HashMap<String, &str>,
    ) -> Result<bool> {
        let mut active = vec![];
        let mut next = "";
        for uid in &v.admins {
            match statuses.get(uid).copied().unwrap_or_default() {
                s @ ("D" | "B") => next = s,
                "I" => {
                    if next != "B" {
                        next = "I"
                    }
                }
                _ => active.push(uid.clone()),
            }
        }
        if matches!(
            text(row, "moderationStatus"),
            "blocked" | "rejected" | "under-review"
        ) {
            return Ok(true);
        }
        if !next.is_empty() && !active.is_empty() {
            next = "UR"
        }
        let (current, saved) = (text(row, "status"), text(row, "statusBeforeSuppression"));
        let hidden = matches!(current, "UR" | "D" | "I" | "B");
        let restore = next.is_empty();
        let mut previous = current;
        let mut update = if restore {
            if !hidden || kind == "asset" && active.is_empty() {
                return Ok(true);
            }
            if kind == "event" {
                let capacity = count(row, "capacityTotal");
                if capacity > 0
                    && count(row, "acceptedMembers").max(v.members.len() as i64) >= capacity
                {
                    return Ok(true);
                }
            }
            next = if saved.is_empty() { "A" } else { saved };
            doc! {"$inc":{"version":1_i64},"$set":{"status":next},"$unset":{"statusBeforeSuppression":1}}
        } else {
            if current == next && !saved.is_empty() {
                return Ok(true);
            }
            if hidden {
                previous = saved
            }
            if previous.is_empty() {
                previous = "A"
            }
            doc! {"$inc":{"version":1_i64},"$set":{"status":next,"statusBeforeSuppression":previous}}
        };
        // A retry must still deliver this exact transition after the status has changed.
        let mut work = doc! {"id":uuid::Uuid::new_v4().to_string(),"revision":next_version(row).max(1),
        "actor":text(row,"updatedUser"),"available":restore,"profileStatus":true};
        if kind == "asset" {
            work.insert("counterUsers", Bson::Array(Vec::new()));
            if !restore {
                work.insert("reason", next);
            }
        } else if !restore {
            work.insert("attachmentReason", next);
        }
        if let Some(notice) = self.notice(kind, id, row, next, previous, active, &v.members) {
            work.insert("notification", mongodb::bson::to_bson(&notice)?);
        }
        update.insert("$push", doc! {"lifecycleWork":work});
        let mut q = doc! {"lifecycleWork.31":{"$exists":false},"_id":row.get("_id"),"version":row.get("version"),"status":row.get("status"),"moderationStatus":row.get("moderationStatus")};
        if !text(row, "updatedDate").is_empty() {
            q.insert("updatedDate", row.get("updatedDate"));
        }
        let db = self.outbox.db;
        if db
            .collection::<Document>(&format!("{kind}s"))
            .update_one(q, update)
            .await?
            .matched_count
            == 0
        {
            return Ok(false);
        }
        Ok(true)
    }

    fn notice(
        &self,
        kind: &str,
        id: &str,
        row: &Document,
        next: &str,
        previous: &str,
        mut audience: Vec<String>,
        members: &[String],
    ) -> Option<NotificationIntent> {
        let mut scope = if kind == "event" {
            "event-active-admins"
        } else {
            "asset-active-managers"
        };
        let change = match next {
            "A" => "restored",
            "UR" => "review",
            "I" | "D" | "B" => {
                audience = if kind == "event" {
                    scope = "event-members";
                    let admins = admin_ids(row);
                    members
                        .iter()
                        .filter(|id| !admins.contains(id))
                        .cloned()
                        .collect()
                } else {
                    scope = "asset-requesters";
                    row.get_array("requests")
                        .into_iter()
                        .flatten()
                        .filter_map(Bson::as_document)
                        .map(|p| text(p, "userId"))
                        .filter(|uid| *uid != text(row, "ownerUserId"))
                        .map(String::from)
                        .collect()
                };
                "unavailable"
            }
            _ => return None,
        };
        let recipients = distinct_ids(audience.iter().map(String::as_str));
        if recipients.is_empty() {
            return None;
        }
        let name = format!("{kind}-{change}");
        let label = |key: &str| self.labels.get(key).map(String::as_str).unwrap_or_default();
        let title = if text(row, "title").is_empty() {
            label(kind)
        } else {
            text(row, "title")
        };
        let logo = "/assets/logo/heart.webp";
        let icon = if text(row, "imageUrl").is_empty() {
            logo
        } else {
            text(row, "imageUrl")
        };
        Some(NotificationIntent {
            r#type: name.clone(),
            entity_type: kind.into(),
            entity_id: id.into(),
            recipient_scope: scope.into(),
            recipient_user_ids: recipients,
            title: label(&format!("notification.kind.{name}.title")).into(),
            body: label(&format!("notification.kind.{name}.message"))
                .replace(&format!("{{{kind}Title}}"), title),
            click_url: "/game".into(),
            icon_url: icon.into(),
            badge_url: logo.into(),
            tag: format!("{name}-{id}"),
            payload: BTreeMap::from([
                (format!("{kind}Id"), id.into()),
                (format!("{kind}Title"), title.into()),
                (format!("{kind}Status"), next.into()),
                ("previousStatus".into(), previous.into()),
            ]),
            created_user: text(row, "updatedUser").into(),
        })
    }
}
