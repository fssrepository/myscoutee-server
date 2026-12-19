use super::{activities_members::text, activities_resources::authorization_event_id};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::domain::accounts::count;

pub(super) fn literal(value: &str) -> String {
    format!(r"\Q{}\E", value.replace(r"\E", r"\E\\E\Q"))
}

async fn group_pending(db: &Database, parent: &str, sub: &str, mingle: bool) -> Result<i64> {
    let root = literal(parent);
    let mut filter = doc! {"ownerId":{"$regex":format!("^{root}(?:$|:slot:)")},"subEventId":sub,"status":{"$ne":"D"}};
    let pattern = if mingle {
        filter.insert("subEventId", doc! {"$regex":"^mingle-round-"});
        format!("^{root}:mingle-round-[^:]+:table:")
    } else {
        let stage = literal(sub);
        format!("^{root}:(?:{stage}:|slot:.*:{stage}:)")
    };
    let mut pending = db
        .collection::<Document>("activityMembers")
        .count_documents(doc! {"ownerType":"group","ownerId":{"$regex":pattern},"status":"pending"})
        .await? as i64;
    let mut rows = db
        .collection::<Document>("activitySubEventStageRuntime")
        .find(filter)
        .projection(doc! {"groupResourceMetricsByAssetOwnerId":1})
        .await?;
    while let Some(row) = rows.try_next().await? {
        let Ok(groups) = row.get_document("groupResourceMetricsByAssetOwnerId") else {
            continue;
        };
        for owners in groups.values().filter_map(Bson::as_document) {
            for metrics in owners.values().filter_map(Bson::as_document) {
                for m in metrics.values().filter_map(Bson::as_document) {
                    pending += count(m, "pending");
                }
            }
        }
    }
    Ok(pending)
}

pub(super) async fn sync_tournament_parent(db: &Database, owner: &str, sub: &str) -> Result<()> {
    let parent = authorization_event_id(owner, "");
    if parent.is_empty() || sub.is_empty() {
        return Ok(());
    }
    let pending = group_pending(db, parent, sub, false).await?;
    let events = db.collection::<Document>("events");
    let mut rows = events
        .find(doc! {"sourceId":parent})
        .projection(doc! {"subEvents.id":1,"subEvents.groupsPending":1,"mode":1})
        .await?;
    let mut mingle = None;
    while let Some(row) = rows.try_next().await? {
        let mut filter = doc! {"_id":row.get("_id"),"sourceId":parent};
        let mut patch = Document::new();
        let mut activity = 0;
        for (i, v) in row.get_array("subEvents").into_iter().flatten().enumerate() {
            let Some(item) = v.as_document() else {
                continue;
            };
            if text(item, "id") == sub {
                filter.insert(format!("subEvents.{i}.id"), sub);
                patch.insert(format!("subEvents.{i}.groupsPending"), pending as i32);
                activity += pending;
            } else {
                activity += count(item, "groupsPending");
            }
        }
        if patch.is_empty() {
            if !text(&row, "mode").eq_ignore_ascii_case("Mingle")
                || !sub.starts_with("mingle-round-")
            {
                continue;
            }
            if mingle.is_none() {
                mingle = Some(group_pending(db, parent, sub, true).await?)
            }
            activity = mingle.unwrap_or_default();
        }
        patch.insert("activity", activity as i32);
        events.update_one(filter, doc! {"$set":patch}).await?;
    }
    Ok(())
}
