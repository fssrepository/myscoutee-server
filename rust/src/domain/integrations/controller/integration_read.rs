use crate::domain::assets::{
    dto::assets_dtos::{AssetDetail, AssetExplorePage, AssetExploreQuery},
    service::{asset_explore_query::query_visible_assets_page, assets::asset_detail},
};
use crate::domain::groups::{
    dto::community_group_dtos::Request, service::community_group_reads::read,
};
use axum::{
    Json, Router,
    extract::{Path, Query},
    http::StatusCode,
    routing::get,
};
use myscoutee_base::domain::integrations::{
    config::integration_token_authentication_filter::Client,
    controller::{Api, page_limit},
};
use serde::Deserialize;
use serde_json::Value;

pub fn routes() -> Router<Api> {
    Router::new()
        .route("/integrations/v1/events", get(event_page))
        .route("/integrations/v1/events/{id}/details", get(read_event))
        .route("/integrations/v1/ratings", get(ratings))
        .route("/integrations/v1/campaigns", get(campaign_page))
        .route("/integrations/v1/campaigns/{id}", get(campaign_detail))
        .route(
            "/integrations/v1/campaign-history/{id}",
            get(campaign_history),
        )
        .route("/integrations/v1/cases", get(case_page))
        .route("/integrations/v1/cases/{id}", get(case_detail))
        .route("/integrations/v1/services", get(service_page))
        .route("/integrations/v1/services/{id}", get(service_detail))
        .route("/integrations/v1/announcements", get(announcement_page))
        .route(
            "/integrations/v1/announcements/{id}",
            get(announcement_detail),
        )
        .route("/integrations/v1/scheduled-tasks", get(task_page))
        .route("/integrations/v1/assets", get(asset_page))
        .route("/integrations/v1/assets/{id}", get(read_asset))
        .route("/integrations/v1/groups", get(list))
        .route("/integrations/v1/groups/{id}", get(detail))
}

type Response = Result<Json<Value>, StatusCode>;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    r#type: Option<String>,
    scope: Option<String>,
    status: Option<String>,
    kind: Option<String>,
    case_type: Option<String>,
    community_id: Option<String>,
    voting: Option<String>,
    mode: Option<String>,
    direction: Option<String>,
    campaign_id: Option<String>,
    bucket: Option<String>,
    category: Option<String>,
    limit: Option<String>,
    cursor: Option<String>,
}
async fn event_page(c: Client, Query(q): Query<Page>) -> Response {
    if !c.personal_read() {
        return Err(StatusCode::FORBIDDEN);
    }
    let bucket = match q.bucket.as_deref().unwrap_or_default() {
        "" | "events" => "items",
        "hosting" => "my-events",
        b @ ("attending" | "invitations" | "trash") => b,
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    crate::domain::events::service::activity_event_lists::list_events(
        &c.db,
        &c.profile,
        bucket,
        Some(q.size()?),
        q.cursor.as_deref().unwrap_or_default(),
    )
    .await
    .map(Json)
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn read_event(
    c: Client,
    Path(id): Path<String>,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    if !c.personal_read() {
        return Err(StatusCode::FORBIDDEN);
    }
    crate::domain::events::service::activities_events::load_event_detail(&c.db, &c.profile, &id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

async fn ratings(
    c: Client,
    Query(q): Query<Page>,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    use crate::domain::affinity::{
        dto::rates_dtos::RateQuery, service::activity_rate_page::query_page,
    };
    if !c.personal_read() {
        return Err(StatusCode::FORBIDDEN);
    }
    let request = RateQuery {
        limit: Some(q.size()?),
        _user_id: c.identity.owner_user_id.clone(),
        mode: q
            .mode
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "single".into()),
        direction: q
            .direction
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "given".into()),
        sort: Some("recent".into()),
        cursor: q.cursor,
        campaign_id: q.campaign_id,
        ..Default::default()
    };
    query_page(&c.db, &c.profile, request)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn asset_page(
    c: Client,
    Query(q): Query<Page>,
) -> Result<Json<AssetExplorePage>, StatusCode> {
    if !c.personal_read() {
        return Err(StatusCode::FORBIDDEN);
    }
    let request = AssetExploreQuery {
        page_size: Some(q.size()?),
        r#type: q
            .r#type
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "Transport".into()),
        category: q.category.unwrap_or_default(),
        cursor: q.cursor.unwrap_or_default(),
        ..Default::default()
    };
    query_visible_assets_page(&c.db, &c.profile, &request)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn read_asset(c: Client, Path(id): Path<String>) -> Result<Json<AssetDetail>, StatusCode> {
    if !c.personal_read() {
        return Err(StatusCode::FORBIDDEN);
    }
    asset_detail(&c.db, &c.profile, id.trim(), "", "")
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

async fn list(c: Client, Query(q): Query<Page>) -> Response {
    if !c.personal_read() {
        return Err(StatusCode::FORBIDDEN);
    }
    let limit = q.size()?;
    let bucket = q
        .bucket
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "explore".into());
    read(
        &c.db,
        &c.profile,
        Request {
            bucket: Some(bucket),
            category: q.category,
            cursor: q.cursor,
            limit: Some(limit),
            ..Default::default()
        },
        None,
        false,
    )
    .await
    .map(Json)
}

async fn detail(c: Client, Path(id): Path<String>) -> Response {
    if !c.personal_read() {
        return Err(StatusCode::FORBIDDEN);
    }
    read(&c.db, &c.profile, Request::default(), Some(&id), false)
        .await
        .map(Json)
}

use crate::domain::{
    campaigns::service::campaigns,
    community::service::{
        community_access, community_announcements as announcements, community_cases as cases,
        community_scheduled_tasks as tasks, service_offerings as offerings,
    },
    integrations::service::group_integration_capabilities::group_kind,
};
use myscoutee_base::domain::chat::mapper::chat::text;
impl Page {
    fn size(&self) -> Result<i32, StatusCode> {
        let n = self
            .limit
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("20")
            .parse()
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        page_limit(n).map_err(|_| StatusCode::BAD_REQUEST)?;
        Ok(n)
    }
    fn campaign(self, id: &str, target: Option<String>) -> Result<campaigns::Query, StatusCode> {
        let limit = self.size()?;
        Ok(campaigns::Query {
            _user_id: id.to_owned(),
            target_user_id: target,
            scope: self.scope,
            status: self.status,
            kind: self.kind,
            category: self.category,
            cursor: self.cursor,
            page_size: Some(limit.to_string()),
            search: None,
            sort: None,
        })
    }
    fn cases(self, id: &str) -> Result<cases::Query, StatusCode> {
        let limit = self.size()?;
        Ok(cases::Query {
            _user_id: id.into(),
            status: self.status,
            case_type: self.case_type,
            cursor: self.cursor,
            page_size: Some(limit.to_string()),
            range_start: None,
            range_end: None,
        })
    }
}

pub(super) async fn community_actor(c: &Client) -> Result<&str, StatusCode> {
    if c.admin
        || c.operator
        || group_kind(&c.db, text(&c.profile, "workspaceGroupId")).await? != "community"
    {
        return Err(StatusCode::FORBIDDEN);
    }
    community_access::actor(&c.db, &c.profile).await
}
async fn community_reader(c: &Client) -> Result<&str, StatusCode> {
    if !c.personal_read() {
        return Err(StatusCode::FORBIDDEN);
    }
    community_actor(c).await
}
async fn work_reader(c: &Client) -> Result<mongodb::bson::Document, StatusCode> {
    if !c.personal_read() {
        return Err(StatusCode::FORBIDDEN);
    }
    campaigns::actor(&c.db, &c.profile).await
}

async fn campaign_page(c: Client, Query(q): Query<Page>) -> Response {
    let viewer = work_reader(&c).await?;
    campaigns::page(&c.db, &viewer, q.campaign(&c.identity.owner_user_id, None)?)
        .await
        .map(Json)
}
async fn campaign_history(
    c: Client,
    Path(target): Path<String>,
    Query(q): Query<Page>,
) -> Response {
    let viewer = work_reader(&c).await?;
    campaigns::history(
        &c.db,
        &viewer,
        q.campaign(&c.identity.owner_user_id, Some(target))?,
    )
    .await
    .map(Json)
}
async fn campaign_detail(c: Client, Path(id): Path<String>) -> Response {
    campaigns::detail(&c.db, &work_reader(&c).await?, &id)
        .await
        .map(Json)
}
async fn case_page(c: Client, Query(q): Query<Page>) -> Response {
    let actor = community_reader(&c).await?;
    cases::page(&c.db, actor, q.cases(&c.identity.owner_user_id)?)
        .await
        .map(Json)
}
async fn case_detail(c: Client, Path(id): Path<String>) -> Response {
    cases::detail(&c.db, community_reader(&c).await?, &id, false)
        .await
        .map(Json)
}
async fn task_page(c: Client, Query(q): Query<Page>) -> Response {
    let actor = community_reader(&c).await?;
    tasks::page(&c.db, actor, q.cases(&c.identity.owner_user_id)?)
        .await
        .map(Json)
}
async fn service_page(c: Client, Query(q): Query<Page>) -> Response {
    let actor = community_reader(&c).await?;
    let limit = q.size()?;
    let scope = q
        .scope
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "own".into());
    let status = q
        .status
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "published".into());
    let query = offerings::Query {
        scope,
        status,
        category: q.category.unwrap_or_default(),
        search: String::new(),
        max_distance_km: None,
        ids: None,
        cursor: q.cursor,
        size: Some(limit.to_string()),
    };
    offerings::page(&c.db, actor, query).await.map(Json)
}
async fn service_detail(c: Client, Path(id): Path<String>) -> Response {
    offerings::detail(&c.db, community_reader(&c).await?, &id)
        .await
        .map(Json)
}
async fn announcement_page(c: Client, Query(q): Query<Page>) -> Response {
    let actor = community_reader(&c).await?;
    let limit = q.size()?;
    let query = announcements::Query {
        _user_id: c.identity.owner_user_id.clone(),
        community_id: q.community_id.ok_or(StatusCode::BAD_REQUEST)?,
        status: q.status,
        voting: q.voting,
        cursor: q.cursor,
        page_size: Some(limit.to_string()),
    };
    announcements::page(&c.db, actor, query).await.map(Json)
}
async fn announcement_detail(c: Client, Path(id): Path<String>) -> Response {
    announcements::detail(&c.db, community_reader(&c).await?, &id)
        .await
        .map(Json)
}
