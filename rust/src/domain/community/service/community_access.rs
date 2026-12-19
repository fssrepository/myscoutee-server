use super::community_case_counter_work::text;
use crate::domain::{
    accounts::repository::community_group_profiles::workspace, groups::api::base_groups::BASE_IDS,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result as DbResult,
};
use myscoutee_base::common::mongo_id;
pub async fn actor<'a>(db: &Database, profile: &'a Document) -> Result<&'a str, StatusCode> {
    let actor = match text(profile, "accountUserId") {
        "" => text(profile, "userId"),
        id => id,
    };
    if actor.is_empty() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    workspace(db, actor, BASE_IDS[1]).await?;
    Ok(actor)
}

fn admin_filter(actor: &str) -> Document {
    doc! {"ownerType":"community","userId":actor,"status":"accepted","role":"Admin"}
}
pub(super) async fn admin(db: &Database, group: &str, actor: &str) -> DbResult<bool> {
    if group.is_empty() {
        return Ok(false);
    }
    let mut filter = admin_filter(actor);
    filter.insert("ownerId", group);
    Ok(db
        .collection::<Document>("activityMembers")
        .find_one(filter)
        .projection(doc! {"_id":1})
        .await?
        .is_some())
}
pub(super) async fn member_groups(
    db: &Database,
    actor: &str,
    admin_only: bool,
) -> DbResult<Vec<String>> {
    let mut scope = admin_filter(actor);
    if !admin_only {
        scope.remove("role");
    }
    let mut members = db
        .collection::<Document>("activityMembers")
        .find(scope)
        .projection(doc! {"ownerId":1})
        .await?;
    let mut ids = Vec::new();
    while let Some(m) = members.try_next().await? {
        ids.push(mongo_id::value(text(&m, "ownerId")))
    }
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let filter = doc! {"_id":{"$in":ids,"$nin":BASE_IDS.to_vec()},"groupType":"community","lifecycleStatus":{"$nin":["deleted","under-review"]}};
    let mut rows = db
        .collection::<Document>("communityGroups")
        .find(filter)
        .projection(doc! {"_id":1})
        .await?;
    let mut groups = Vec::new();
    while let Some(row) = rows.try_next().await? {
        groups.push(document_id(&row))
    }
    Ok(groups)
}
pub(super) fn document_id(row: &Document) -> String {
    match row.get("_id") {
        Some(Bson::ObjectId(id)) => id.to_hex(),
        Some(Bson::String(s)) => s.clone(),
        _ => text(row, "id").to_owned(),
    }
}

impl super::community_case_counter_work::Audience {
    pub(super) fn member(&self, actor: &str) -> bool {
        self.accepted.iter().any(|m| text(m, "userId") == actor)
    }
    pub(super) fn select(
        &self,
        all: bool,
        selected: Option<Vec<String>>,
    ) -> Result<Vec<String>, StatusCode> {
        let mut accepted = std::collections::HashSet::new();
        let mut audience = Vec::new();
        for m in &self.accepted {
            let id = text(m, "userId");
            if accepted.insert(id) && all {
                audience.push(id.to_owned());
            }
        }
        if all {
            return Ok(audience);
        }
        let mut ids = selected
            .filter(|ids| ids.len() <= 10000)
            .ok_or(StatusCode::BAD_REQUEST)?;
        if ids.iter().any(|id| !accepted.contains(id.as_str())) {
            return Err(StatusCode::BAD_REQUEST);
        }
        ids.retain(|id| accepted.remove(id.as_str()));
        Ok(ids)
    }
}
