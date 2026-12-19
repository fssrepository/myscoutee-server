use crate::domain::integrations::service::integration_event_query as events;
use axum::{
    Json, Router,
    extract::{Path, Query},
    http::StatusCode,
    routing::{get, post},
};
use myscoutee_base::domain::integrations::{
    config::integration_token_authentication_filter::Client, controller::Api,
};
use serde::Deserialize;
use serde_json::Value;

pub fn routes() -> Router<Api> {
    super::integration_read::routes()
        .merge(import_routes())
        .route(
            "/integrations/v1/query/operator/revenue-reports",
            get(operator_reports),
        )
        .route(
            "/integrations/v1/query/operator/measurements",
            get(operator_reports),
        )
        .merge(super::integration_domain::routes())
        .route(
            "/integrations/v1/groups/{groupId}/invites",
            post(group_invites),
        )
        .route(
            "/integrations/v1/events/{eventId}/invites",
            post(event_invites),
        )
        .route("/integrations/v1/events/{eventId}", get(event))
        .route(
            "/integrations/v1/events/{eventId}/encounters",
            get(encounters),
        )
}

type Response = Result<Json<Value>, StatusCode>;
async fn event(client: Client, Path(id): Path<String>) -> Response {
    if client.admin || client.operator {
        return Err(StatusCode::FORBIDDEN);
    }
    events::event(&client.db, &client.identity.owner_user_id, &id)
        .await
        .map(Json)
}

#[derive(Deserialize)]
struct Page {
    offset: Option<String>,
    limit: Option<String>,
}
async fn encounters(client: Client, Path(id): Path<String>, Query(page): Query<Page>) -> Response {
    if client.admin || client.operator {
        return Err(StatusCode::FORBIDDEN);
    }
    let number = |raw: Option<String>, default: i32| -> Result<i32, StatusCode> {
        raw.filter(|v| !v.is_empty()).map_or(Ok(default), |v| {
            v.parse().map_err(|_| StatusCode::BAD_REQUEST)
        })
    };
    events::encounters(
        &client.db,
        &client.identity.owner_user_id,
        &id,
        number(page.offset, 0)?,
        number(page.limit, 1000)?,
    )
    .await
    .map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InviteRequest {
    participant_ids: Vec<String>,
}
type Invites = Result<Json<InviteRequest>, axum::extract::rejection::JsonRejection>;
async fn event_invites(client: Client, Path(id): Path<String>, body: Invites) -> Response {
    invites(client, "event", &id, body).await
}
async fn group_invites(client: Client, Path(id): Path<String>, body: Invites) -> Response {
    invites(client, "community", &id, body).await
}
async fn invites(client: Client, kind: &str, id: &str, body: Invites) -> Response {
    if client.admin || client.operator {
        return Err(StatusCode::FORBIDDEN);
    }
    let Json(req) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    crate::domain::integrations::service::integration_participant_invite::create(
        &client.db,
        &client.profile,
        &client.identity.owner_user_id,
        kind,
        id,
        req.participant_ids,
    )
    .await
    .map(Json)
}

use super::super::service::integration_sync::{Batch, Image, Import, Resource};
use axum::{
    Extension,
    extract::{DefaultBodyLimit, FromRequest, Multipart, Request, State},
};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone)]
pub struct ImportResources {
    pub store: Option<Arc<myscoutee_base::domain::media::S3Store>>,
    pub redis: myscoutee_base::common::redis::Client,
}

fn import_routes() -> Router<Api> {
    Router::new()
        .route(
            "/integrations/v1/events",
            post(import_batch).layer(Extension(Resource::Event)),
        )
        .route(
            "/integrations/v1/assets",
            post(import_batch).layer(Extension(Resource::Asset)),
        )
        .route(
            "/integrations/v1/campaigns",
            post(import_batch).layer(Extension(Resource::Campaign)),
        )
        .layer(DefaultBodyLimit::max(10 << 20))
}

async fn parse_import(req: Request) -> Result<(Batch, HashMap<String, Image>), StatusCode> {
    let bad = StatusCode::BAD_REQUEST;
    let mut images = HashMap::new();
    let mime = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim();
    if mime.eq_ignore_ascii_case("application/json") {
        let Json(batch) = Json::<Batch>::from_request(req, &()).await.map_err(|e| {
            if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
                e.status()
            } else {
                bad
            }
        })?;
        return Ok((batch, images));
    }
    if !mime.eq_ignore_ascii_case("multipart/form-data") {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let mut parts = Multipart::from_request(req, &()).await.map_err(|_| bad)?;
    let mut batch = None;
    while let Some(field) = parts.next_field().await.map_err(|e| e.status())? {
        let key = field.name().ok_or(bad)?;
        if key == "request" {
            if batch.is_some() {
                return Err(bad);
            }
            batch = Some(
                serde_json::from_slice(&field.bytes().await.map_err(|e| e.status())?)
                    .map_err(|_| bad)?,
            );
            continue;
        }
        let key = key.trim().to_ascii_lowercase();
        let name = field
            .file_name()
            .filter(|v| !v.is_empty())
            .ok_or(bad)?
            .to_owned();
        let mime = field.content_type().unwrap_or_default().to_owned();
        let data = field.bytes().await.map_err(|e| e.status())?;
        if images.insert(key, Image { name, mime, data }).is_some() {
            return Err(bad);
        }
    }
    Ok((batch.ok_or(bad)?, images))
}

async fn import_batch(
    State(api): State<Api>,
    c: Client,
    Extension(resource): Extension<Resource>,
    Extension(resources): Extension<ImportResources>,
    req: Request,
) -> Result<Json<Value>, StatusCode> {
    if c.admin || c.operator {
        return Err(StatusCode::FORBIDDEN);
    }
    let (batch, images) = parse_import(req).await?;
    Import {
        client: &c,
        resource,
        store: resources.store.as_deref(),
        redis: &resources.redis,
        outbox: api.outbox(&c),
    }
    .create(batch, images)
    .await
    .map(Json)
}

async fn operator_reports(
    uri: axum::http::Uri,
    client: Client,
    axum::Extension(labels): axum::Extension<[myscoutee_base::domain::localization::Cache; 2]>,
    Query(q): Query<crate::domain::operator::service::operator_report_delivery::ReportQuery>,
) -> Response {
    if !client.operator || !client.identity.access_mode.allows_read() {
        return Err(StatusCode::FORBIDDEN);
    }
    let config = crate::domain::registry::Registry::load(client.demo);
    let service = crate::domain::operator::service::operator_registry::OperatorRegistry {
        db: &client.db,
        config: &config,
        actor: "",
        labels: &labels[usize::from(client.demo)],
        accept: "en",
    };
    use crate::domain::operator::service::operator_report_delivery::ReportKind;
    let kind = if uri.path().ends_with("/measurements") {
        ReportKind::Measurement
    } else {
        ReportKind::Revenue
    };
    service.reports(kind, q).await.map(Json)
}
