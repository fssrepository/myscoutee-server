use super::admin_ideas::content_author;
use crate::domain::{
    administration::service::administrative_actor,
    help::{dto::help_center_dtos::RevisionSave, service::help_center::HelpCenter},
};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode},
    routing::{delete, get, post},
};
use myscoutee_base::{
    common::bootstrap::header,
    domain::{
        accounts::{AccountLogin, auth::Authenticated},
        help::Config,
        localization::Cache,
    },
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone, Copy)]
struct Kind(&'static str);

pub fn routes(login: Arc<AccountLogin>, config: Config, labels: [Cache; 2]) -> Router {
    let mut router = Router::new();
    for kind in ["help", "privacy", "terms", "explanation"] {
        let path = format!("/admin/{kind}");
        router = router.merge(
            Router::new()
                .route(&path, get(handle))
                .route(&format!("{path}/revisions"), post(handle))
                .route(
                    &format!("{path}/revisions/{{revisionId}}/activate"),
                    post(handle),
                )
                .route(&format!("{path}/revisions/{{revisionId}}"), delete(handle))
                .layer(Extension(Kind(kind))),
        );
    }
    router.layer(Extension((config, labels))).with_state(login)
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Target {
    revision_id: String,
}

async fn handle(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Extension(Kind(kind)): Extension<Kind>,
    Extension((config, labels)): Extension<(Config, [Cache; 2])>,
    headers: HeaderMap,
    method: Method,
    Path(target): Path<Target>,
    Query(params): Query<std::collections::HashMap<String, String>>,
    body: Bytes,
) -> Result<Json<Value>, StatusCode> {
    let (action, request) = if method == Method::GET {
        (
            "",
            RevisionSave {
                actor_user_id: params.get("adminUserId").cloned(),
                context_key: params.get("contextKey").cloned(),
                lang: params.get("lang").cloned(),
                ..Default::default()
            },
        )
    } else {
        let request = if body.is_empty() {
            RevisionSave::default()
        } else {
            serde_json::from_slice::<Option<RevisionSave>>(&body)
                .map_err(|_| StatusCode::BAD_REQUEST)?
                .unwrap_or_default()
        };
        let action = if method == Method::DELETE {
            "delete"
        } else if target.revision_id.is_empty() {
            "create"
        } else {
            "activate"
        };
        (action, request)
    };
    let requested = request.actor_user_id.as_deref().unwrap_or_default().trim();
    let admin = administrative_actor::resolve(&login, &a, requested).await?;
    let author = content_author(&login, &a, requested);
    let center = HelpCenter {
        db: &a.db,
        config,
        group: admin.group.as_deref(),
        kind,
        actor: &author,
        messages: &labels[usize::from(a.demo)],
        accept: header(&headers, "accept-language"),
        telemetry: Some((&a.redis, a.demo)),
    };
    center
        .execute(action, &target.revision_id, request)
        .await
        .map(Json)
}
