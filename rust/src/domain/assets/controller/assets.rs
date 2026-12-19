use super::super::{
    dto::assets_dtos::{
        Asset, AssetAvailabilityQuery, AssetDeleteRequest, AssetDetail, AssetExploreQuery,
        AssetMakeManagerRequest, AssetMemberStatusChangeRequest, AssetOccupancyPage,
        AssetOccupancyRow, AssetOccupancyStat, AssetReplaceRequest, AssetRequestsSaveRequest,
        AssetUpsertRequest, TicketPage, TicketSync, TicketValidation,
    },
    service::{
        asset_availability::{load_occupancy, load_occupancy_stats},
        asset_explore_query::{query_visible_assets, query_visible_assets_page},
        asset_handover::{leave_ownership, take_over},
        asset_manager::change_asset_manager,
        asset_member_action::member_action,
        asset_replace,
        asset_save::{AssetSave, save_asset},
        asset_status,
        asset_ticket_validation::validate_ticket,
        asset_tickets::query_tickets,
        assets::{asset_account, asset_detail, query_assets},
        ticket_sync::sync_tickets,
    },
};
use axum::{
    Json, Router,
    extract::{Path, Query, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated};
use serde_json::Value;
use std::sync::Arc;
pub fn routes(login: Arc<AccountLogin>) -> Router {
    Router::new()
        .route("/assets", get(assets))
        .route("/assets/members/action", post(member))
        .route("/assets/upsert", post(upsert))
        .route("/assets/requests", post(save_requests))
        .route("/assets/replace", post(replace))
        .route("/assets/delete", status_route(Action::Trash))
        .route("/assets/leave-ownership", status_route(Action::Leave))
        .route("/assets/take-over", status_route(Action::TakeOver))
        .route("/assets/restore", status_route(Action::Restore))
        .route("/assets/make-manager", post(manager::<false>))
        .route("/assets/revoke-manager", post(manager::<true>))
        .route("/assets/explore", get(explore))
        .route("/assets/{assetId}/availability", get(availability))
        .route(
            "/assets/{assetId}/availability/stats",
            get(availability_stats),
        )
        .route("/assets/{assetId}", get(detail))
        .route("/assets/tickets", get(tickets))
        .route("/assets/tickets/sync", post(sync))
        .route("/assets/tickets/validate", post(validate))
        .with_state(login)
}
async fn load(
    a: &Authenticated,
    order: &Option<String>,
    page: i32,
    size: i32,
) -> Result<(Vec<Value>, usize), StatusCode> {
    query_tickets(
        &a.db,
        &a.principal.actor.user_id,
        order.as_deref().unwrap_or(""),
        page,
        size,
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn tickets(a: Authenticated, Query(q): Query<TicketPage>) -> Result<Json<Value>, StatusCode> {
    let (items, total) = load(&a, &q.order, q.page.unwrap_or(0), q.page_size.unwrap_or(20)).await?;
    Ok(Json(serde_json::json!({"items":items, "total":total})))
}
async fn sync(
    a: Authenticated,
    body: Result<Json<TicketSync>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let q = body.map_err(|_| StatusCode::BAD_REQUEST)?.0;
    let (rows, _) = load(&a, &q.order, 0, i32::MAX).await?;
    Ok(Json(sync_tickets(&rows, q)))
}

async fn validate(
    axum::extract::State(login): axum::extract::State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<TicketValidation>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(request) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    validate_ticket(
        &a.db,
        user,
        request.code.as_deref().unwrap_or_default(),
        &login.roles(a.demo).outbox,
    )
    .await
    .map(Json)
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn manager<const REVOKE: bool>(
    axum::extract::State(login): axum::extract::State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<AssetMakeManagerRequest>, JsonRejection>,
) -> Result<Response, StatusCode> {
    let Json(request) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let result =
        change_asset_manager(&a.db, user, request, REVOKE, &login.roles(a.demo).outbox).await?;
    Ok(match result {
        Some(row) => Json(row).into_response(),
        None => StatusCode::OK.into_response(),
    })
}

fn calendar_owner(a: &Authenticated) -> &str {
    let actor = &a.principal.actor;
    actor
        .identity
        .as_ref()
        .filter(|p| p.user_id == actor.user_id)
        .map(|p| p.account_user_id.trim())
        .filter(|id| !id.is_empty())
        .or_else(|| {
            a.principal
                .user
                .as_ref()
                .map(asset_account)
                .filter(|id| !id.is_empty())
        })
        .unwrap_or(&actor.user_id)
}

async fn availability(
    a: Authenticated,
    Path(asset): Path<String>,
    Query(q): Query<AssetAvailabilityQuery>,
) -> Result<Json<AssetOccupancyPage<AssetOccupancyRow>>, StatusCode> {
    load_occupancy(&a.db, calendar_owner(&a), asset.trim(), &q)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn availability_stats(
    a: Authenticated,
    Path(asset): Path<String>,
    Query(q): Query<AssetAvailabilityQuery>,
) -> Result<Json<AssetOccupancyPage<AssetOccupancyStat>>, StatusCode> {
    load_occupancy_stats(&a.db, calendar_owner(&a), asset.trim(), &q)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn explore(
    a: Authenticated,
    Query(q): Query<AssetExploreQuery>,
) -> Result<Response, StatusCode> {
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    if q.page.is_some()
        || q.page_size.is_some()
        || [&q.cursor, &q.order, &q.start_at_iso, &q.end_at_iso]
            .iter()
            .any(|s| !s.trim().is_empty())
    {
        query_visible_assets_page(&a.db, user, &q)
            .await
            .map(|p| Json(p).into_response())
    } else {
        query_visible_assets(&a.db, user, &q)
            .await
            .map(|items| Json(items).into_response())
    }
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn assets(a: Authenticated) -> Result<Json<Vec<Asset>>, StatusCode> {
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    query_assets(&a.db, user)
        .await
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

#[derive(serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct BorrowScope {
    event_id: String,
    sub_event_id: String,
}

async fn detail(
    a: Authenticated,
    Path(id): Path<String>,
    Query(q): Query<BorrowScope>,
) -> Result<Response, StatusCode> {
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let result: Option<AssetDetail> = asset_detail(
        &a.db,
        user,
        id.trim(),
        q.event_id.trim(),
        q.sub_event_id.trim(),
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(match result {
        Some(row) => Json(row).into_response(),
        None => StatusCode::OK.into_response(),
    })
}

#[derive(Clone, Copy)]
enum Action {
    Trash,
    Restore,
    Leave,
    TakeOver,
}
fn status_route(action: Action) -> axum::routing::MethodRouter<Arc<AccountLogin>> {
    post(move |login, a, body| change_status(action, login, a, body))
}
async fn change_status(
    action: Action,
    axum::extract::State(login): axum::extract::State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<AssetDeleteRequest>, JsonRejection>,
) -> Result<Response, StatusCode> {
    use myscoutee_base::domain::administration::{AdminTelemetryEvent, service::admin_telemetry};
    let Json(q) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let outbox = login.roles(a.demo).outbox;
    let (card, changed, key) = match action {
        Action::Leave => {
            let row = leave_ownership(&outbox, user, &q).await?;
            let changed = row.is_some();
            (row, changed, "asset.owner.left")
        }
        Action::TakeOver => (take_over(&outbox, user, &q).await?, false, ""),
        Action::Trash | Action::Restore => {
            let restore = matches!(action, Action::Restore);
            let (row, changed) = asset_status::change_status(&outbox, user, &q, restore).await?;
            (
                row,
                changed,
                if restore {
                    "asset.restored"
                } else {
                    "asset.trashed"
                },
            )
        }
    };
    if changed {
        admin_telemetry::record(
            &a.redis,
            a.demo,
            None,
            AdminTelemetryEvent {
                event_key: key.into(),
                domain: "assets".into(),
                entity_id: q.asset_id.as_deref().unwrap_or_default().trim().into(),
                actor_user_id: asset_account(user).into(),
                amount: Some(1),
                ..Default::default()
            },
        )
        .await;
    }
    Ok(match card {
        Some(row) => Json(row).into_response(),
        None => StatusCode::OK.into_response(),
    })
}

async fn replace(
    axum::extract::State(login): axum::extract::State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<AssetReplaceRequest>, JsonRejection>,
) -> Result<(), StatusCode> {
    use myscoutee_base::domain::administration::{AdminTelemetryEvent, service::admin_telemetry};
    let Json(q) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    for id in asset_replace::replace(&login.roles(a.demo).outbox, user, &q).await? {
        admin_telemetry::record(
            &a.redis,
            a.demo,
            None,
            AdminTelemetryEvent {
                event_key: "asset.trashed".into(),
                domain: "assets".into(),
                entity_id: id,
                actor_user_id: asset_account(user).into(),
                amount: Some(1),
                ..Default::default()
            },
        )
        .await;
    }
    Ok(())
}

async fn upsert(
    axum::extract::State(login): axum::extract::State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<AssetUpsertRequest>, JsonRejection>,
) -> Result<Response, StatusCode> {
    let Json(q) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    save(login, a, AssetSave::Editor(&q)).await
}
async fn save_requests(
    axum::extract::State(login): axum::extract::State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<AssetRequestsSaveRequest>, JsonRejection>,
) -> Result<Response, StatusCode> {
    let Json(q) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    save(login, a, AssetSave::Requests(&q)).await
}
async fn save(
    login: Arc<AccountLogin>,
    a: Authenticated,
    q: AssetSave<'_>,
) -> Result<Response, StatusCode> {
    use myscoutee_base::domain::administration::{AdminTelemetryEvent, service::admin_telemetry};
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let Some(card) = save_asset(&login.roles(a.demo).outbox, user, q).await? else {
        return Ok(StatusCode::OK.into_response());
    };
    if let Some(owner) = &card.owner_user_id {
        admin_telemetry::record(
            &a.redis,
            a.demo,
            None,
            AdminTelemetryEvent {
                event_key: "asset.saved".into(),
                domain: "assets".into(),
                entity_id: card.id.clone(),
                actor_user_id: owner.clone(),
                amount: Some(1),
                ..Default::default()
            },
        )
        .await;
    }
    Ok(Json(card).into_response())
}

async fn member(
    axum::extract::State(login): axum::extract::State<Arc<AccountLogin>>,
    a: Authenticated,
    body: Result<Json<AssetMemberStatusChangeRequest>, JsonRejection>,
) -> Result<Response, StatusCode> {
    use myscoutee_base::domain::administration::{AdminTelemetryEvent, service::admin_telemetry};
    let Json(q) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let Some((result, key)) = member_action(&login.roles(a.demo).outbox, user, &q).await? else {
        return Ok(StatusCode::OK.into_response());
    };
    if !key.is_empty() {
        admin_telemetry::record(
            &a.redis,
            a.demo,
            None,
            AdminTelemetryEvent {
                event_key: key.into(),
                domain: "assets".into(),
                entity_id: result.asset_id.clone(),
                actor_user_id: result.user_id.clone(),
                amount: Some(1),
                ..Default::default()
            },
        )
        .await;
    }
    Ok(Json(result).into_response())
}
