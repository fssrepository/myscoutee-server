use crate::domain::{
    accounts::repository::account_menu_counter::apply_menu_change,
    groups::api::base_groups::BASE_IDS,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::{Error, Result},
    options::ReturnDocument,
};
use myscoutee_base::{
    common::{
        changes::{Changes, Subscription},
        iso, parse_exact_instant, receipt_id,
    },
    domain::accounts::{count, profile_strings},
};
use std::{collections::HashSet, sync::Arc, time::Duration};
use time::OffsetDateTime;
use tokio::time::Instant;

pub(super) const TASKS: &str = "communityScheduledTasks";
pub(super) const CASES: &str = "serviceCases";
pub(super) const ANNOUNCEMENTS: &str = "communityAnnouncements";

pub(super) fn text<'a>(row: &'a Document, key: &str) -> &'a str {
    row.get_str(key).unwrap_or_default()
}
fn value<'a>(row: &'a Document, key: &str) -> &'a Bson {
    row.get(key).unwrap_or(&Bson::Null)
}

#[derive(Default)]
pub(super) struct Audience {
    pub name: String,
    pub active: bool,
    pub id: String,
    pub accepted: Vec<Document>,
    pub(super) admins: Vec<String>,
}

impl Audience {
    pub(super) async fn load(db: &Database, id: &str) -> Result<Self> {
        let mut a = Self {
            id: id.to_owned(),
            ..Default::default()
        };
        if id.is_empty() {
            return Ok(a);
        }
        let filter = doc! {"_id":myscoutee_base::common::mongo_id::value(id),"groupType":"community","lifecycleStatus":{"$nin":["deleted","under-review"]}};
        let Some(group) = db
            .collection::<Document>("communityGroups")
            .find_one(filter)
            .projection(doc! {"name":1})
            .await?
        else {
            return Ok(a);
        };
        a.name = text(&group, "name").to_owned();
        a.active = true;
        a.accepted = db
            .collection::<Document>("activityMembers")
            .find(doc! {"ownerType":"community","ownerId":id,"status":"accepted"})
            .projection(doc! {"userId":1,"role":1,"votingEligible":1})
            .await?
            .try_collect()
            .await?;
        a.admins = a
            .accepted
            .iter()
            .filter(|m| text(m, "role") == "Admin")
            .map(|m| text(m, "userId").to_owned())
            .collect();
        Ok(a)
    }
    async fn contribution(
        &self,
        db: &Database,
        collection: &str,
        row: &Document,
    ) -> Result<Contribution> {
        let mut c = Contribution::default();
        match collection {
            TASKS => {
                c.bucket = if row.get_bool("deleted") == Ok(true) {
                    "communityTask_trash"
                } else if row.get_bool("enabled") == Ok(true) {
                    "communityTask_active"
                } else {
                    "communityTask_paused"
                }
                .to_owned();
                if value(row, "communityId") == &Bson::Null {
                    c.visible.insert(text(row, "ownerAccountId").to_owned());
                } else if !BASE_IDS.contains(&self.id.as_str()) {
                    let allowed = profile_strings(row, "audienceAccountIds");
                    for m in &self.accepted {
                        let uid = text(m, "userId");
                        if text(m, "role") == "Admin"
                            || row.get_bool("audienceAll") == Ok(true)
                            || allowed.iter().any(|id| id == uid)
                        {
                            c.visible.insert(uid.to_owned());
                        }
                    }
                }
            }
            CASES => {
                c.bucket = format!(
                    "communityCase_{}__{}",
                    text(row, "status"),
                    text(row, "caseType")
                )
                .replace('-', "_");
                if !BASE_IDS.contains(&self.id.as_str()) {
                    c.admins = self.admins.clone()
                }
                c.visible
                    .extend(profile_strings(row, "participantAccountIds"));
                c.visible.extend(c.admins.iter().cloned());
            }
            _ => return self.vote_contribution(db, row).await,
        }
        Ok(c)
    }
}

#[derive(Default)]
pub(super) struct Contribution {
    pub bucket: String,
    pub visible: HashSet<String>,
    pub eligible: HashSet<String>,
    pub admins: Vec<String>,
    pub workspace: Option<String>,
    pub expires: Option<String>,
}
fn active(bucket: &str) -> i32 {
    i32::from(!bucket.is_empty() && !bucket.starts_with("communityCase_trash__"))
}

impl Contribution {
    fn state(
        &self,
        collection: &str,
        row: &Document,
        previous: Option<&Document>,
    ) -> Option<Document> {
        let empty = Document::new();
        let before = previous
            .and_then(|s| s.get_document("recipients").ok())
            .unwrap_or(&empty);
        let mut recipients = before.clone();
        let mut pending = Vec::<Document>::new();
        let id = row
            .get_object_id("_id")
            .map(|oid| oid.to_hex())
            .unwrap_or_else(|_| text(row, "_id").to_owned());
        let prefix = match collection {
            CASES => "case",
            TASKS => "scheduled",
            _ => "vote",
        };
        let source = format!("{prefix}-{}", receipt_id(&id));
        for uid in before
            .keys()
            .chain(self.visible.iter().filter(|u| !before.contains_key(*u)))
        {
            let old = before.get_document(uid).unwrap_or(&empty);
            let prior = text(old, "bucket");
            let next = if self.visible.contains(uid) {
                self.bucket.as_str()
            } else {
                ""
            };
            let mut delta = Document::new();
            if prior != next {
                if !prior.is_empty() {
                    delta.insert(prior, -1);
                }
                if !next.is_empty() {
                    delta.insert(next, 1);
                }
                if collection == CASES {
                    delta.insert("communityCases", active(next) - active(prior));
                }
            }
            let eligible = self.eligible.contains(uid);
            if eligible != (old.get_bool("eligible") == Ok(true)) {
                delta.insert("votes", if eligible { 1 } else { -1 });
            }
            if delta.is_empty() {
                continue;
            }
            let revision = count(old, "revision") + 1;
            let mut change =
                doc! {"userId":uid,"revision":revision,"sourceKey":&source,"deltas":delta};
            if let Some(id) = &self.workspace {
                change.insert("workspaceGroupId", id);
            }
            pending.push(change);
            let mut entry = doc! {"revision":revision};
            if !next.is_empty() {
                entry.insert("bucket", next);
            }
            if collection == ANNOUNCEMENTS {
                entry.insert("eligible", eligible);
            }
            recipients.insert(uid, entry);
        }
        let mut state = doc! {"recipients":recipients};
        if collection == ANNOUNCEMENTS {
            if pending.is_empty()
                && previous.is_some_and(|s| {
                    value(s, "sourceVersion") == value(row, "version")
                        && s.get_str("expiresAtIso").ok() == self.expires.as_deref()
                })
            {
                return None;
            }
            state.insert("sourceVersion", value(row, "version").clone());
            if let Some(expiry) = &self.expires {
                state.insert("expiresAtIso", expiry);
            }
        } else {
            if pending.is_empty()
                && previous.is_some_and(|s| {
                    profile_strings(s, "admins")
                        .into_iter()
                        .collect::<HashSet<_>>()
                        == self.admins.iter().cloned().collect()
                })
            {
                return None;
            }
            state.insert("admins", &self.admins);
        }
        state.insert("pending", pending);
        Some(state)
    }
}

pub(crate) async fn finish_changes(
    db: &Database,
    collection: &str,
    row: &Document,
    field: &str,
) -> Result<()> {
    let Some(pending) = row
        .get_document(field)
        .ok()
        .and_then(|s| s.get_array("pending").ok())
        .filter(|p| !p.is_empty())
    else {
        return Ok(());
    };
    for item in pending {
        let change = item
            .as_document()
            .ok_or_else(|| Error::custom("invalid community counter change"))?;
        let delta = change.get_document("deltas").map_err(Error::custom)?;
        apply_menu_change(
            db,
            text(change, "userId"),
            change.get_str("workspaceGroupId").ok(),
            text(change, "sourceKey"),
            count(change, "revision"),
            delta,
        )
        .await
        .map_err(Error::custom)?;
    }
    let key = format!("{field}.pending");
    db.collection::<Document>(collection)
        .update_one(
            doc! {"_id":value(row,"_id"),&key:pending},
            doc! {"$set":{&key:[]}},
        )
        .await?;
    Ok(())
}

pub(super) async fn sync_contributions(
    db: &Database,
    collection: &str,
    mut row: Document,
    members: Option<&Audience>,
) -> Result<()> {
    let c = db.collection::<Document>(collection);
    let field = if collection == ANNOUNCEMENTS {
        "voteCounters"
    } else {
        "counterState"
    };
    for _ in 0..8 {
        finish_changes(db, collection, &row, field).await?;
        let previous = row.get_document(field).ok();
        if members.is_none() && previous.is_some() && collection != ANNOUNCEMENTS {
            return Ok(());
        }
        let loaded;
        let a = match members {
            Some(a) => a,
            None => {
                loaded = Audience::load(db, text(&row, "communityId")).await?;
                &loaded
            }
        };
        let projection = a.contribution(db, collection, &row).await?;
        let Some(state) = projection.state(collection, &row, previous) else {
            return Ok(());
        };
        let mut filter = doc! {"_id":value(&row,"_id"),"version":value(&row,"version")};
        let mut update = doc! {"$set":{field:state}};
        if collection == ANNOUNCEMENTS {
            filter.insert(
                "voteCounters.recipients",
                previous
                    .and_then(|s| s.get("recipients"))
                    .cloned()
                    .unwrap_or(Bson::Null),
            );
        } else {
            update.insert("$inc", doc! {"version":1_i64});
        }
        if let Some(changed) = c
            .find_one_and_update(filter, update)
            .return_document(ReturnDocument::After)
            .await?
        {
            return finish_changes(db, collection, &changed, field).await;
        }
        let Some(current) = c.find_one(doc! {"_id":value(&row,"_id")}).await? else {
            return Ok(());
        };
        row = current;
    }
    Err(Error::custom("concurrent community counter changes"))
}

pub async fn group_admins_changed(db: &Database, id: &str) -> Result<()> {
    let members = Audience::load(db, id).await?;
    for collection in [TASKS, CASES, ANNOUNCEMENTS] {
        let mut filter = doc! {"communityId":id};
        if collection == CASES {
            filter.insert("baseGroupId", BASE_IDS[1]);
        }
        let mut cursor = db
            .collection::<Document>(collection)
            .find(filter)
            .sort(doc! {"_id":1})
            .batch_size(50)
            .await?;
        while let Some(row) = cursor.try_next().await? {
            sync_contributions(db, collection, row, Some(&members)).await?;
        }
    }
    Ok(())
}

pub fn watch(stream: &Changes, db: Database) {
    for (collection, name) in [
        (TASKS, "CommunityTaskCounterWork"),
        (CASES, "CommunityCaseCounterWork"),
        (ANNOUNCEMENTS, "CommunityVoteCounters"),
    ] {
        let fields = if collection == ANNOUNCEMENTS {
            vec![
                "status",
                "voting",
                "deadlineIso",
                "closedAtIso",
                "ballots",
                "voteCounters",
            ]
        } else {
            vec!["counterState"]
        };
        let db = db.clone();
        stream.watch(Subscription {
            name,
            collections: vec![collection],
            fields,
            before_wakeup: None,
            disconnect: None,
            run: Arc::new(move || {
                let db = db.clone();
                Box::pin(async move { recover_counters(&db, collection).await })
            }),
        });
    }
}

async fn recover_counters(db: &Database, collection: &str) -> Result<Option<Instant>> {
    let c = db.collection::<Document>(collection);
    let filter = if collection == ANNOUNCEMENTS {
        doc! {"$or":[{"voteCounters":null},{"voteCounters.pending.0":{"$exists":true}},{"voteCounters.expiresAtIso":{"$ne":null,"$lte":iso(OffsetDateTime::now_utc())}},{"$expr":{"$ne":["$voteCounters.sourceVersion","$version"]}}]}
    } else {
        doc! {"baseGroupId":BASE_IDS[1],"$or":[{"counterState":null},{"counterState.pending.0":{"$exists":true}}]}
    };
    let mut rows = c.find(filter).limit(20).await?;
    let mut seen = 0;
    while let Some(row) = rows.try_next().await? {
        seen += 1;
        if let Err(e) = sync_contributions(db, collection, row, None).await {
            if collection != CASES {
                return Err(e);
            }
            seen = 20;
        }
    }
    if seen >= 20 {
        return Ok(Some(Instant::now() + Duration::from_secs(10)));
    }
    if collection == ANNOUNCEMENTS
        && let Some(next) = c
            .find_one(doc! {"voteCounters.expiresAtIso":{"$ne":null}})
            .projection(doc! {"voteCounters.expiresAtIso":1})
            .sort(doc! {"voteCounters.expiresAtIso":1})
            .await?
        && let Ok(state) = next.get_document("voteCounters")
        && let Some(deadline) = parse_exact_instant(text(state, "expiresAtIso"))
    {
        return Ok(Some(
            Instant::now()
                + Duration::try_from(deadline - OffsetDateTime::now_utc()).unwrap_or_default(),
        ));
    }
    Ok(None)
}

// Store pending counter changes together with the version they describe.
pub(super) async fn save_record(
    db: &Database,
    collection: &str,
    mut row: Document,
    old: Option<&Document>,
    audience: &Audience,
) -> std::result::Result<Document, axum::http::StatusCode> {
    use axum::http::StatusCode;
    use mongodb::error::{ErrorKind, WriteFailure};
    let storage = StatusCode::SERVICE_UNAVAILABLE;
    let records = db.collection::<Document>(collection);
    if let Some(old) = old {
        finish_changes(db, collection, old, "counterState")
            .await
            .map_err(|_| storage)?;
    }
    let previous = old.and_then(|v| v.get_document("counterState").ok());
    let projection = audience
        .contribution(db, collection, &row)
        .await
        .map_err(|_| storage)?;
    let state = projection
        .state(collection, &row, previous)
        .unwrap_or_else(|| {
            let mut state = previous.cloned().unwrap_or_default();
            state.insert("pending", Bson::Array(vec![]));
            state
        });
    row.insert("counterState", state);
    let write_error = |e: mongodb::error::Error| match e.kind.as_ref() {
        ErrorKind::Write(WriteFailure::WriteError(e)) if e.code == 11000 => StatusCode::CONFLICT,
        ErrorKind::Command(e) if e.code == 11000 => StatusCode::CONFLICT,
        _ => storage,
    };
    if let Some(old) = old {
        let version = version(old).ok_or(StatusCode::CONFLICT)?;
        row.insert("version", version + 1);
        let result = records
            .replace_one(doc! {"_id":value(old,"_id"),"version":version}, &row)
            .await
            .map_err(write_error)?;
        if result.matched_count != 1 {
            return Err(StatusCode::CONFLICT);
        }
    } else {
        row.insert("version", 0i64);
        records.insert_one(&row).await.map_err(write_error)?;
    }
    finish_changes(db, collection, &row, "counterState")
        .await
        .map_err(|_| storage)?;
    if let Ok(state) = row.get_document_mut("counterState") {
        state.insert("pending", Bson::Array(vec![]));
    }
    Ok(row)
}
pub(super) fn version(row: &Document) -> Option<i64> {
    row.get_i64("version")
        .ok()
        .or_else(|| row.get_i32("version").ok().map(i64::from))
}
