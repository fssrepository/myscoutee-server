use super::{
    home_user_profile::{load, text},
    user_experience_profiles::experiences,
};
use crate::domain::accounts::config::group_workspace_filter::account_path;
use crate::domain::accounts::repository::community_group_profiles::{activate, workspace};
use crate::domain::groups::mapper::community_group_mapper::workspace as descriptor;
use axum::http::{StatusCode, Uri};
use futures_util::future::BoxFuture;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::domain::accounts::{Principal, query};
use serde_json::{Value, json};

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub fn select(
    db: Database,
    account: Document,
    uri: Uri,
) -> BoxFuture<'static, Result<(Document, Option<Value>), StatusCode>> {
    Box::pin(async move {
        if account_path(uri.path()) {
            return Ok((account, None));
        }
        let extended = uri.path() == "/auth/me/profile-ext";
        let requested = if extended {
            query(&uri, "groupId")
        } else {
            None
        };
        let id = requested
            .as_deref()
            .unwrap_or_else(|| text(&account, "activeWorkspaceGroupId"));
        if id.trim().is_empty() {
            return Ok((account, None));
        }
        let uid = text(&account, "userId");
        let (group, member, selected) = workspace(&db, uid, id).await?;
        let workspace = extended.then(|| descriptor(&group, &member, &selected));
        Ok((selected, workspace))
    })
}

fn user(mut value: Value) -> Value {
    if let Some(obj) = value.as_object_mut() {
        for k in ["counterOverrides", "filterCount", "filterPreferences"] {
            obj.remove(k);
        }
    }
    value
}
pub(super) async fn extended(
    db: &Database,
    mut p: Principal,
    uri: &Uri,
    result: Value,
) -> Result<Value, StatusCode> {
    let u = p.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let entries = experiences(db, text(u, "userId"))
        .await
        .map_err(|_| STORAGE)?;
    let workspace = p.workspace.take();
    let mut account_profile = Value::Null;
    if workspace.is_some() {
        let account = db
            .collection::<Document>("users")
            .find_one(doc! {"userId":text(u,"accountUserId"),"accountUserId":null})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::UNAUTHORIZED)?;
        p.admin = false;
        p.operator = account.get_bool("operator").unwrap_or_default();
        p.user = Some(account);
        let value = p.profile("").ok_or(StatusCode::UNAUTHORIZED)?;
        account_profile = user(load(db, &p, uri, value).await.map_err(|_| STORAGE)?);
    } else if !text(u, "accountUserId").is_empty() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let mut response = json!({"workspace":workspace,"accountProfile":account_profile,"counterOverrides":result["counterOverrides"],"filterCount":result["filterCount"],"filterPreferences":result["filterPreferences"]});
    response["profileExt"] =
        json!({"profile":user(result),"experienceEntries":entries,"affiliateCode":null});
    if let Some(id) = query(uri, "groupId") {
        let selected = if id.trim().is_empty() {
            Bson::Null
        } else {
            Bson::String(id)
        };
        activate(db, &p.actor.user_id, selected).await?;
    }
    Ok(response)
}
