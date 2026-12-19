use crate::domain::groups::service::community_group_admission as admission;
use crate::domain::groups::{
    dto::community_group_dtos::Request, service::community_group_reads::read,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

pub fn routes(login: Arc<AccountLogin>) -> Router {
    Router::new()
        .route("/groups", get(page).post(save))
        .route("/groups/workspaces", get(workspaces))
        .route("/groups/join", post(join))
        .route("/groups/report", post(report))
        .route("/groups/{id}", get(detail))
        .route("/groups/sync", post(sync))
        .with_state(login)
}

type Response = Result<Json<Value>, StatusCode>;
#[derive(Deserialize)]
struct Identity {
    #[serde(rename = "userId")]
    _user_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    #[serde(rename = "userId")]
    _user_id: String,
    bucket: Option<String>,
    page_size: Option<String>,
    category: Option<String>,
    cursor: Option<String>,
    sort: Option<String>,
}
async fn load(a: Authenticated, q: Request, id: Option<&str>, sync: bool) -> Response {
    let profile = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    read(&a.db, profile, q, id, sync).await.map(Json)
}

async fn page(a: Authenticated, Query(q): Query<Page>) -> Response {
    let limit = q
        .page_size
        .as_deref()
        .filter(|v| !v.is_empty())
        .unwrap_or("20")
        .parse()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let bucket = q
        .bucket
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "explore".into());
    load(
        a,
        Request {
            bucket: Some(bucket),
            limit: Some(limit),
            category: q.category,
            cursor: q.cursor,
            sort: q.sort,
            ..Default::default()
        },
        None,
        false,
    )
    .await
}
async fn detail(a: Authenticated, Path(id): Path<String>, Query(_): Query<Identity>) -> Response {
    load(a, Request::default(), Some(&id), false).await
}
async fn sync(a: Authenticated, body: Result<Json<Request>, JsonRejection>) -> Response {
    load(a, body.map_err(|_| StatusCode::BAD_REQUEST)?.0, None, true).await
}

async fn workspaces(
    a: Authenticated,
    Query(_): Query<Identity>,
) -> Result<Json<Vec<Value>>, StatusCode> {
    let profile = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    admission::workspaces(&a.db, profile).await.map(Json)
}

#[derive(Deserialize)]
struct Command {
    #[serde(rename = "groupId")]
    group_id: String,
}

async fn join(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<Command>, JsonRejection>,
) -> Response {
    let cmd = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    if cmd.group_id.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let profile = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    admission::join(&a.db, profile, &cmd.group_id, &login.roles(a.demo).outbox)
        .await
        .map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    group_id: String,
    details: Option<String>,
}
async fn report(
    a: Authenticated,
    body: Result<Json<Report>, JsonRejection>,
) -> Result<(), StatusCode> {
    use crate::domain::{
        content::service::community_report, groups::service::community_group_reads::actor,
    };
    use myscoutee_base::domain::administration::{AdminTelemetryEvent, service::admin_telemetry};
    let cmd = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    if cmd.group_id.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let profile = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let user = actor(&a.db, profile).await?;
    let uid = user
        .get_str("userId")
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let (g, _) = admission::visible_group(&a.db, &cmd.group_id, uid).await?;
    if g.get_str("ownerUserId") == Ok(uid) {
        return Err(StatusCode::FORBIDDEN);
    }
    let details = cmd.details.as_deref().unwrap_or_default().trim();
    if !(12..=2000).contains(&details.encode_utf16().count()) {
        return Err(StatusCode::BAD_REQUEST);
    }
    if let Some(id) = community_report::submit_group(&a.db, uid, &cmd.group_id, details, &g)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        admin_telemetry::record(
            &a.redis,
            a.demo,
            None,
            AdminTelemetryEvent {
                event_key: "report.submitted".into(),
                domain: "moderation".into(),
                entity_id: id,
                actor_user_id: uid.into(),
                ..Default::default()
            },
        )
        .await;
    }
    Ok(())
}

async fn save(
    a: Authenticated,
    body: Result<Json<crate::domain::groups::dto::community_group_dtos::Save>, JsonRejection>,
) -> Response {
    let cmd = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let profile = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    crate::domain::groups::service::community_group_save::save(&a.db, profile, cmd)
        .await
        .map(Json)
}
