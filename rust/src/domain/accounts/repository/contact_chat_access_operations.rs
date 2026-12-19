use super::super::dto::navigator_contacts_dtos::NavigatorContact;
use super::navigator_contacts::update_contacts_count;
use futures_util::TryStreamExt;
use mongodb::{
    Database, IndexModel,
    bson::{self, DateTime, Document, doc},
    error::{Error, Result},
    options::{IndexOptions, ReturnDocument},
};
use myscoutee_base::{common::security::crypto::signatures::sha256, domain::chat::Change};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::time::Instant;

pub const OPERATIONS: &str = "contactAccessOperations";
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    #[serde(rename = "_id")]
    pub id: String,
    pub pair_id: String,
    pub actor: String,
    pub target: String,
    pub workspace: Option<String>,
    pub change: Change,
    pub contact: NavigatorContact,
    pub receipt: Option<Change>,
    lease: Option<String>,
    pub state: String,
    attempts: u32,
}
pub async fn ensure_indexes(db: &Database) -> Result<()> {
    db.collection::<Document>("navigatorContacts")
        .create_index(
            IndexModel::builder()
                .keys(doc! {"userId":1})
                .options(
                    IndexOptions::builder()
                        .unique(true)
                        .name("navigator_contacts_user_id".to_string())
                        .build(),
                )
                .build(),
        )
        .await?;
    let keys = [
        doc! {"state":1,"nextAttemptAt":1},
        doc! {"pairId":1,"state":1},
        doc! {"actor":1},
        doc! {"target":1},
    ];
    db.collection::<Operation>(OPERATIONS)
        .create_indexes(
            keys.into_iter()
                .map(|k| IndexModel::builder().keys(k).build()),
        )
        .await?;
    Ok(())
}
fn hash(value: &str) -> String {
    sha256(value.as_bytes())
        .trim_start_matches("sha256:")
        .into()
}
// Keep the Spring converter's nested record identity when persisting a command.
fn record(value: &impl Serialize) -> Result<Document> {
    let mut d = bson::to_document(value)?;
    if let Some(id) = d.remove("id") {
        d.insert("_id", id);
    }
    Ok(d)
}

pub async fn accept(
    db: &Database,
    actor: &str,
    target: &str,
    workspace: Option<&str>,
    draft: &Change,
    contact: &NavigatorContact,
) -> Result<Option<Operation>> {
    let version = draft
        .version
        .map(|n| n.to_string())
        .unwrap_or_else(|| "null".into());
    let id = hash(&format!("{}@{version}", draft.id));
    let now = DateTime::now();
    let data = doc! {"pairId":&draft.id,"actor":actor,"target":target,"workspace":workspace,"change":record(draft)?,"contact":record(contact)?,"state":"pending","attempts":0,"nextAttemptAt":now,"acceptedAt":now};
    let op = db
        .collection::<Operation>(OPERATIONS)
        .find_one_and_update(doc! {"_id":id}, doc! {"$setOnInsert":data})
        .upsert(true)
        .return_document(ReturnDocument::After)
        .await?;
    Ok(op.filter(|op| {
        op.actor == actor
            && op.target == target
            && op.workspace.as_deref() == workspace
            && op.change.status == draft.status
            && op.change.requested_by == draft.requested_by
            && op.change.version == draft.version
    }))
}
fn lease(now: DateTime) -> [Document; 2] {
    [doc! {"leaseUntil":null}, doc! {"leaseUntil":{"$lte":now}}]
}
pub async fn pending(db: &Database, pair: Option<&str>) -> Result<Vec<Operation>> {
    let now = DateTime::now();
    let (query, sort) = if let Some(pair) = pair {
        (
            doc! {"state":"pending","pairId":pair},
            doc! {"acceptedAt":1},
        )
    } else {
        (
            doc! {"state":"pending","nextAttemptAt":{"$lte":now},"$or":lease(now).to_vec()},
            doc! {"nextAttemptAt":1},
        )
    };
    db.collection::<Operation>(OPERATIONS)
        .find(query)
        .sort(sort)
        .limit(20)
        .await?
        .try_collect()
        .await
}
pub async fn claim(db: &Database, id: &str) -> Result<Option<Operation>> {
    let now = DateTime::now();
    let c = db.collection::<Operation>(OPERATIONS);
    let q = doc! {"_id":id,"state":"pending","$or":lease(now).to_vec()};
    let set = doc! {"lease":uuid::Uuid::new_v4().to_string(),"leaseUntil":DateTime::from_millis(now.timestamp_millis()+60000)};
    if let Some(op) = c
        .find_one_and_update(q, doc! {"$set":set})
        .return_document(ReturnDocument::After)
        .await?
    {
        return Ok(Some(op));
    }
    c.find_one(doc! {"_id":id,"state":"complete"}).await
}
impl Operation {
    async fn update(&self, db: &Database, change: Document) -> Result<()> {
        let q = doc! {"_id":&self.id,"state":"pending","lease":&self.lease};
        if db
            .collection::<Document>(OPERATIONS)
            .update_one(q, change)
            .await?
            .matched_count
            != 1
        {
            return Err(Error::custom("contact operation lease changed"));
        }
        Ok(())
    }
    pub async fn remember(&self, db: &Database, receipt: &Change) -> Result<()> {
        self.update(db, doc! {"$set":{"receipt":record(receipt)?}})
            .await
    }
    pub async fn finish(&self, db: &Database, complete: bool, conflict: bool) -> Result<()> {
        if complete {
            return self.update(db,doc!{"$set":{"state":"complete","completedAt":DateTime::now()},"$unset":{"lease":"","leaseUntil":"","lastFailure":""}}).await;
        }
        let (state, reason) = if conflict {
            ("conflict", "OWNER_CONFLICT")
        } else {
            ("pending", "RETRYABLE")
        };
        let delay = (5_i64 << self.attempts.min(6)).min(300);
        let next = DateTime::from_millis(DateTime::now().timestamp_millis() + delay * 1000);
        self.update(db,doc!{"$set":{"state":state,"lastFailure":reason,"nextAttemptAt":next},"$inc":{"attempts":1},"$unset":{"lease":"","leaseUntil":""}}).await
    }
    pub async fn apply_accounts(&self, db: &Database, v: &Change) -> Result<()> {
        let version = v
            .version
            .ok_or_else(|| Error::custom("missing contact version"))?;
        let key = hash(&self.pair_id);
        let (owner, delta) = if v.status == "pending" {
            (&self.target, 1)
        } else {
            (&self.actor, -1)
        };
        let field = format!("contactPermissionCounterVersions.{key}");
        let users = db.collection::<Document>("users");
        let counter = doc! {"$max":[0,{"$add":[{"$ifNull":["$contactRequestsPending",0]},delta]}]};
        let mut set = doc! {"contactRequestsPending":counter};
        set.insert(&field, version);
        let result = users
            .update_one(
                doc! {"userId":owner,"$expr":newer(&field,version)},
                vec![doc! {"$set":set}],
            )
            .await?;
        if result.matched_count == 0
            && users
                .find_one(doc! {"userId":owner})
                .projection(doc! {"_id":1})
                .await?
                .is_none()
        {
            return Err(Error::custom("missing contact counter owner"));
        }
        if v.status != "approved" {
            return Ok(());
        }
        let profiles = db.collection::<Document>("navigatorContacts");
        let q = doc! {"userId":&self.actor};
        profiles
            .update_one(q.clone(), doc! {"$setOnInsert":{"contacts":[]}})
            .upsert(true)
            .await?;
        let field = format!("contactPermissionVersions.{key}");
        let mut contact = bson::to_document(&self.contact)?;
        contact.insert("id", &self.contact.user_id);
        contact.insert("methods", bson::Array::new());
        let contacts = doc! {"$ifNull":["$contacts",[]]};
        let known = doc! {"$in":[{"$literal":&self.target},{"$ifNull":["$contacts.userId",[]]}]};
        let append = doc! {"$concatArrays":[&contacts,{"$literal":[contact]}]};
        let mut set = doc! {"contacts":{"$cond":[known,contacts,append]},"updatedAtIso":{"$literal":&v.decided_at_iso}};
        set.insert(&field, version);
        profiles
            .update_one(
                doc! {"userId":&self.actor,"$expr":newer(&field,version)},
                vec![doc! {"$set":set}],
            )
            .await?;
        let profile = profiles
            .find_one(q)
            .projection(doc! {"contacts.id":1})
            .await?
            .ok_or_else(|| Error::custom("missing contact owner"))?;
        let n = profile.get_array("contacts").map_or(0, Vec::len);
        update_contacts_count(db, &self.actor, n, Some((&key, version))).await
    }
}
pub(super) fn newer(field: &str, version: i64) -> Document {
    doc! {"$lt":[{"$ifNull":[format!("${field}"),-1_i64]},version]}
}

pub async fn next_attempt(db: &Database) -> Result<Option<Instant>> {
    let zero = DateTime::from_millis(0);
    let due = doc! {"$max":[{"$ifNull":["$nextAttemptAt",zero]},{"$ifNull":["$leaseUntil",zero]}]};
    let mut rows = db
        .collection::<Document>(OPERATIONS)
        .aggregate(vec![
            doc! {"$match":{"state":"pending"}},
            doc! {"$project":{"due":due}},
            doc! {"$sort":{"due":1}},
            doc! {"$limit":1},
        ])
        .await?;
    let Some(row) = rows.try_next().await? else {
        return Ok(None);
    };
    let ms = row
        .get_datetime("due")
        .map(|d| d.timestamp_millis())
        .unwrap_or_default();
    let delay = ms
        .saturating_sub(DateTime::now().timestamp_millis())
        .max(5000);
    Ok(Some(Instant::now() + Duration::from_millis(delay as u64)))
}
