use super::{
    case_participants::{includes, membership},
    community_access::document_id,
    community_case_counter_work::text,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::{common::mongo_id, domain::accounts::profile_strings};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(super) fn documents<'a>(row: &'a Document, key: &str) -> impl Iterator<Item = &'a Document> {
    row.get_array(key)
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
}
pub(super) async fn community_names(
    db: &Database,
    groups: HashSet<String>,
) -> Result<HashMap<String, String>> {
    let mut names = HashMap::new();
    if !groups.is_empty() {
        let keys = groups
            .iter()
            .map(|id| mongo_id::value(id))
            .collect::<Vec<_>>();
        let mut rows = db
            .collection::<Document>("communityGroups")
            .find(doc! {"_id":{"$in":keys}})
            .projection(doc! {"name":1})
            .await?;
        while let Some(row) = rows.try_next().await? {
            names.insert(document_id(&row), text(&row, "name").to_owned());
        }
    }
    Ok(names)
}
pub(super) async fn case_items(
    db: &Database,
    actor: &str,
    rows: &[Document],
    page: bool,
) -> Result<(Vec<Value>, Document)> {
    let mut groups = HashSet::new();
    let mut ids = HashSet::new();
    if page {
        ids.insert(actor.to_owned());
    }
    for row in rows {
        if let Ok(id) = row.get_str("communityId") {
            groups.insert(id.to_owned());
        }
        ids.extend(profile_strings(row, "participantAccountIds"));
        for rec in documents(row, "recommendations") {
            ids.insert(text(rec, "accountId").to_owned());
            ids.insert(text(rec, "providerAccountId").to_owned());
        }
    }
    let names = community_names(db, groups).await?;
    let mut people = HashMap::new();
    if !ids.is_empty() {
        let mut projection = doc! {"userId":1,"name":1,"gender":1,"images":{"$slice":1}};
        if page {
            projection.insert("menuCounters", 1);
        }
        let mut users = db
            .collection::<Document>("users")
            .find(doc! {"userId":{"$in":ids.into_iter().collect::<Vec<_>>()}})
            .projection(projection)
            .await?;
        while let Some(user) = users.try_next().await? {
            people.insert(text(&user, "userId").to_owned(), user);
        }
    }
    let items = rows
        .iter()
        .map(|row| {
            let name = names
                .get(text(row, "communityId"))
                .map(String::as_str)
                .unwrap_or_default();
            case_item(row, actor, name, &people)
        })
        .collect();
    let menu = people
        .get(actor)
        .and_then(|u| u.get_document("menuCounters").ok())
        .cloned()
        .unwrap_or_default();
    Ok((items, menu))
}

// Expose only the fields of the corresponding Java record, including for embedded values.
pub(super) fn fields(row: &Document, keys: &str) -> Value {
    let mut item = json!({});
    for key in keys.split_ascii_whitespace() {
        item[key] = if key == "id" {
            json!(document_id(row))
        } else {
            json!(row.get(key))
        };
    }
    item
}
fn case_item(row: &Document, actor: &str, name: &str, people: &HashMap<String, Document>) -> Value {
    let status = membership(row, actor).0;
    let owner = text(row, "ownerAccountId") == actor;
    let review = owner || status == Some("accepted");
    let mut item = fields(
        row,
        "id communityId ownerAccountId title description caseType status scheduledTaskId dueAtIso createdAtIso updatedAtIso version",
    );
    item["communityName"] = json!(name);
    item["audienceAll"] = json!(row.get_bool("audienceAll").unwrap_or(false));
    let audience = profile_strings(row, "audienceAccountIds");
    item["audienceAccountIds"] = json!(audience);
    item["affectedCount"] = json!(audience.len());
    item["members"]=Value::Array(profile_strings(row,"participantAccountIds").iter().filter_map(|id|{
 let user=people.get(id)?;
 let gender=if text(user,"gender").eq_ignore_ascii_case("woman"){"woman"}else{"man"};
 let avatar=user.get_array("images").ok().and_then(|a|a.first());
 Some(json!({"accountId":id,"name":user.get("name"),"avatarUrl":avatar,"gender":gender,"status":membership(row,id).0}))
 }).collect());
    item["support"] = Value::Array(
        documents(row, "support")
            .map(|s| fields(s, "accountId serviceId status"))
            .collect(),
    );
    item["recommendations"] = Value::Array(
        documents(row, "recommendations")
            .map(|r| {
                let mut rec = fields(r, "accountId providerAccountId serviceId");
                let name = |key: &str| {
                    people
                        .get(text(r, key))
                        .map(|u| text(u, "name"))
                        .unwrap_or_default()
                };
                rec["providerName"] = json!(name("providerAccountId"));
                rec["recommenderName"] = json!(name("accountId"));
                rec
            })
            .collect(),
    );
    item["offers"] = if review { offers(row) } else { json!([]) };
    item["boardTasks"] = tasks(row);
    item["membershipStatus"] = json!(status);
    item["canReviewOffers"] = json!(review);
    item["canChat"] = json!(includes(row, actor, ""));
    item["chatAccountIds"] = json!(profile_strings(row, "chatAccountIds"));
    item["canManage"] = json!(owner);
    item["canTakeOver"] = json!(
        row.get("ownerAccountId")
            .is_none_or(|v| matches!(v, Bson::Null))
            && text(row, "status") != "trash"
            && matches!(status, Some("invited" | "accepted"))
    );
    item["unread"] = json!(
        profile_strings(row, "attentionAccountIds")
            .iter()
            .any(|id| id == actor)
    );
    item
}

fn offers(row: &Document) -> Value {
    Value::Array(documents(row,"offers").map(|o|{
 let mut offer=fields(o,"id providerAccountId serviceId amount currency note status createdAtIso workPolicy refundPolicy");
 for key in ["workPolicies","refundPolicies"]{
 offer[key]=Value::Array(documents(o,key).map(|p|fields(p,"id title description required")).collect());
 }
 offer
 }).collect())
}
pub(super) fn tasks(row: &Document) -> Value {
    Value::Array(documents(row,"boardTasks").map(|t|{
 let mut task=fields(t,"id title description status assigneeAccountIds dependsOnIds startAtIso endAtIso offerIds");
 if task["offerIds"].is_null(){task["offerIds"]=json!([])}
 task
 }).collect())
}
pub(super) fn snapshot(row: &Document) -> String {
    let mut snapshot = fields(
        row,
        "id baseGroupId communityId ownerAccountId title description caseType status audienceAll audienceAccountIds participantAccountIds attentionAccountIds scheduledTaskId dueAtIso createdAtIso updatedAtIso version memberStates chatAccountIds counterState",
    );
    snapshot["support"] = Value::Array(
        documents(row, "support")
            .map(|s| fields(s, "accountId serviceId status"))
            .collect(),
    );
    snapshot["recommendations"] = Value::Array(
        documents(row, "recommendations")
            .map(|s| fields(s, "accountId providerAccountId serviceId"))
            .collect(),
    );
    snapshot["offers"] = offers(row);
    snapshot["boardTasks"] = tasks(row);
    snapshot.to_string()
}
