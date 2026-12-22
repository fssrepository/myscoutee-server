use crate::domain::{
    administration::service::administrative_actor,
    affinity::{dto::admin_params::AdminParamsRequest, service::admin_params::AdminParams},
};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{Method, StatusCode},
    routing::{get, post},
};
use myscoutee_base::domain::{
    accounts::{AccountLogin, auth::Authenticated},
    localization::Cache,
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

pub fn routes(login: Arc<AccountLogin>, labels: [Cache; 2]) -> Router {
    Router::new()
        .route("/admin/affinity-recompute/metrics", get(metrics))
        .route("/admin/params", get(handle).post(handle))
        .route("/admin/params/{sectionKey}/history", get(handle))
        .route("/admin/params/{sectionKey}/revert", post(handle))
        .layer(Extension(labels))
        .with_state(login)
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Target {
    section_key: Option<String>,
    admin_user_id: Option<String>,
}
async fn metrics(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Query(q): Query<Target>,
) -> Result<Json<Value>, StatusCode> {
    let actor =
        administrative_actor::resolve(&login, &a, q.admin_user_id.as_deref().unwrap_or_default())
            .await?;
    Ok(Json(
        crate::domain::affinity::service::affinity_recompute_metrics::snapshot(
            a.demo,
            actor.group.as_deref(),
        ),
    ))
}
async fn handle(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Extension(labels): Extension<[Cache; 2]>,
    method: Method,
    Path(target): Path<Target>,
    Query(query): Query<Target>,
    body: Bytes,
) -> Result<Json<Value>, StatusCode> {
    let mut request = if method == Method::GET {
        AdminParamsRequest {
            admin_user_id: query.admin_user_id,
            ..Default::default()
        }
    } else if body.is_empty() {
        Default::default()
    } else {
        serde_json::from_slice::<Option<AdminParamsRequest>>(&body)
            .map_err(|_| StatusCode::BAD_REQUEST)?
            .unwrap_or_default()
    };
    let action = if target.section_key.is_some() {
        request.section_key = target.section_key;
        if method == Method::GET {
            "history"
        } else {
            "revert"
        }
    } else if method == Method::GET {
        ""
    } else {
        "save"
    };
    let actor = administrative_actor::resolve(
        &login,
        &a,
        request.admin_user_id.as_deref().unwrap_or_default(),
    )
    .await?;
    // Java returns English defaults and the corresponding i18n keys.
    let catalog = labels[usize::from(a.demo)].messages("en").await.snapshot();
    let empty = Default::default();
    let messages = catalog.bundle("en", "", "").data.unwrap_or(&empty);
    AdminParams {
        db: &a.db,
        group: actor.group.as_deref(),
        labels: messages,
        publisher: Some((&login, a.demo, &a.redis)),
    }
    .execute(action, request)
    .await
    .map(Json)
}
