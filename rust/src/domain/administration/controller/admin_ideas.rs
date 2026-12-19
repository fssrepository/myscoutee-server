use crate::domain::{
    administration::service::administrative_actor,
    content::{dto::idea_post_dtos::IdeaPostSave, service::idea_posts::IdeaPosts},
};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{Method, StatusCode},
    routing::{delete, get, post},
};
use myscoutee_base::domain::{
    accounts::{AccountLogin, auth::Authenticated},
    administration::{AdminTelemetryEvent, service::admin_telemetry},
    help::Config,
    media::S3Store,
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
type Output = Result<Json<Value>, StatusCode>;
#[derive(Clone)]
struct Editor {
    config: Config,
    store: Option<Arc<S3Store>>,
}

pub fn routes(login: Arc<AccountLogin>, config: Config, store: Option<Arc<S3Store>>) -> Router {
    Router::new()
        .route("/admin/ideas", get(list).post(write))
        .route("/admin/ideas/{postId}", delete(write))
        .route("/admin/ideas/{postId}/restore", post(write))
        .layer(Extension(Editor { config, store }))
        .with_state(login)
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct List {
    admin_user_id: String,
    lang: String,
    status: String,
    cursor: String,
    page_size: Option<String>,
}
async fn list(
    State(login): State<Arc<AccountLogin>>,
    Extension(editor): Extension<Editor>,
    a: Authenticated,
    Query(q): Query<List>,
) -> Output {
    let size = match q.page_size.as_deref() {
        None => None,
        Some("") => Some(10),
        Some(s) => Some(s.parse().map_err(|_| StatusCode::BAD_REQUEST)?),
    };
    let admin = administrative_actor::resolve(&login, &a, &q.admin_user_id).await?;
    let posts = IdeaPosts {
        db: &a.db,
        group: admin.group.as_deref(),
        languages: editor.config,
    };
    posts
        .admin(&q.lang, &q.status, &q.cursor, size)
        .await
        .map(Json)
}

#[derive(Deserialize)]
struct Target {
    #[serde(rename = "postId")]
    id: Option<String>,
}
pub(super) fn content_author(login: &AccountLogin, a: &Authenticated, requested: &str) -> String {
    if !requested.is_empty() {
        requested
    } else if login.config.firebase_enabled() {
        a.principal.actor.email.trim()
    } else {
        "admin"
    }
    .to_owned()
}

async fn write(
    State(login): State<Arc<AccountLogin>>,
    Extension(editor): Extension<Editor>,
    a: Authenticated,
    method: Method,
    Path(target): Path<Target>,
    body: Bytes,
) -> Output {
    let request: IdeaPostSave = if body.is_empty() {
        Default::default()
    } else {
        serde_json::from_slice::<Option<IdeaPostSave>>(&body)
            .map_err(|_| StatusCode::BAD_REQUEST)?
            .unwrap_or_default()
    };
    let requested = request.actor_user_id.as_deref().unwrap_or_default().trim();
    let admin = administrative_actor::resolve(&login, &a, requested).await?;
    let author = content_author(&login, &a, requested);
    let posts = IdeaPosts {
        db: &a.db,
        group: admin.group.as_deref(),
        languages: editor.config,
    };
    let (key, result) = if let Some(id) = target.id {
        let trash = method == Method::DELETE;
        (
            if trash {
                "article.deleted"
            } else {
                "article.restored"
            },
            posts.trash(&id, &author, trash).await?,
        )
    } else {
        (
            "article.saved",
            posts
                .save(request, &author, editor.store.as_deref(), a.demo)
                .await?,
        )
    };
    admin_telemetry::record(
        &a.redis,
        a.demo,
        posts.group,
        AdminTelemetryEvent {
            event_key: key.into(),
            domain: "content".into(),
            entity_id: result["id"].as_str().unwrap_or_default().into(),
            actor_user_id: author,
            ..Default::default()
        },
    )
    .await;
    Ok(Json(result))
}
