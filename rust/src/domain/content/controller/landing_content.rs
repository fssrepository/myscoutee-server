use super::super::{repository::landing_articles::slides, service::idea_posts::IdeaPosts};
use crate::domain::platform::service::country_partition::supported_countries;
use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use myscoutee_base::{
    common::bootstrap::{Databases, header, is_demo},
    domain::{
        accounts::controller::eligibility::location_eligibility,
        help::{Config, active},
        localization::Cache,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
type Output = Result<Json<Value>, StatusCode>;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const STORAGE: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Request {
    lang: String,
    session_kind: String,
    group_id: String,
    page: String,
    page_size: String,
    cursor: String,
    latitude: String,
    longitude: String,
}
impl Request {
    fn ideas<'a>(
        &'a self,
        db: &'a Databases,
        config: Config,
        h: &HeaderMap,
    ) -> Result<IdeaPosts<'a>, StatusCode> {
        let group = (!self.group_id.trim().is_empty()).then_some(self.group_id.as_str());
        if group.is_some_and(|id| !config.groups.contains(&id)) {
            return Err(StatusCode::NOT_FOUND);
        }
        Ok(IdeaPosts {
            db: db.select(h, &self.session_kind),
            languages: config,
            group,
        })
    }
}
pub fn routes(db: &Databases, config: Config, labels: [Cache; 2]) -> Router {
    Router::new()
        .route("/landing/articles", get(articles))
        .route(
            "/landing/content",
            get(content).layer(axum::Extension(labels)),
        )
        .with_state((db.clone(), config))
}

async fn articles(
    State((db, config)): State<(Databases, Config)>,
    headers: HeaderMap,
    Query(q): Query<Request>,
) -> Output {
    let ideas = q.ideas(&db, config, &headers)?;
    let (lang, _) = config.language(&q.lang, header(&headers, "accept-language"));
    let page = if q.page.is_empty() {
        0
    } else {
        q.page.parse().map_err(|_| BAD)?
    };
    let size = if q.page_size.is_empty() {
        10
    } else {
        q.page_size.parse().map_err(|_| BAD)?
    };
    ideas
        .public(lang, &q.cursor, page, size, false)
        .await
        .map(Json)
}

async fn content(
    axum::Extension(labels): axum::Extension<[Cache; 2]>,
    State((db, config)): State<(Databases, Config)>,
    headers: HeaderMap,
    Query(q): Query<Request>,
) -> Output {
    let ideas = q.ideas(&db, config, &headers)?;
    let lang = config.language(&q.lang, header(&headers, "accept-language"));
    let coord = |s: &str| {
        (!s.is_empty())
            .then(|| s.parse::<f64>())
            .transpose()
            .map_err(|_| BAD)
    };
    let available = match (coord(&q.latitude)?, coord(&q.longitude)?) {
        (Some(lat), Some(lon)) if lat.is_finite() && lon.is_finite() => {
            location_eligibility(
                ideas.db,
                lat,
                lon,
                &labels[usize::from(is_demo(&headers, &q.session_kind))],
                header(&headers, "accept-language"),
            )
            .await?
        }
        _ => Value::Null,
    };
    let mut preview = ideas.public(lang.0, "", 0, 8, true).await?;
    let mut result = json!({"groupId":ideas.group,"supportedCountries":supported_countries(ideas.db).await.map_err(|_|STORAGE)?,"slides":slides(ideas.db,ideas.group).await.map_err(|_|STORAGE)?});
    result["loginAvailability"] = available;
    result["ideas"] = preview["records"].take();
    result["ideasTotal"] = preview["total"].take();
    for kind in ["privacy", "terms"] {
        result[kind] = active(ideas.db, kind, lang, "", ideas.group)
            .await
            .map_err(|_| STORAGE)?;
    }
    Ok(Json(result))
}
