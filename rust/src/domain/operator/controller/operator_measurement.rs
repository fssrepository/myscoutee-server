use super::super::service::{
    operator_registry::OperatorRegistry,
    operator_report_delivery::{ReportKind, ReportQuery},
    operator_revenue,
};
use crate::domain::registry::Registry;
use axum::{
    Extension, Json, Router,
    extract::{Path, Query},
    http::{HeaderMap, Method, StatusCode},
    routing::{get, post},
};
use myscoutee_base::{
    common::bootstrap::header,
    domain::{
        accounts::{AccountLogin, auth::Operator},
        localization::Cache,
    },
};
use std::sync::Arc;

pub(super) fn routes() -> Router<Arc<AccountLogin>> {
    Router::new()
        .route("/operator/revenue", get(handle))
        .route("/operator/revenue/settlements", get(settlements))
        .route("/operator/revenue/reports", get(handle))
        .route("/operator/revenue/synchronize", post(handle))
        .route("/operator/revenue/reports/{reportId}/requeue", post(handle))
        .route("/operator/measurements/synchronize", post(handle))
        .route("/operator/measurements/reports", get(handle))
        .route(
            "/operator/measurements/reports/{reportId}/requeue",
            post(handle),
        )
}

async fn handle(
    Operator(a): Operator,
    Extension(labels): Extension<[Cache; 2]>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    method: Method,
    Query(q): Query<ReportQuery>,
    id: Option<Path<String>>,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    let config = Registry::load(a.demo);
    let s = OperatorRegistry {
        db: &a.db,
        config: &config,
        actor: "",
        labels: &labels[usize::from(a.demo)]
            .messages(header(&headers, "accept-language"))
            .await,
        accept: header(&headers, "accept-language"),
    };
    let kind = if uri.path().starts_with("/operator/revenue") {
        ReportKind::Revenue
    } else {
        ReportKind::Measurement
    };
    let value = if uri.path() == "/operator/revenue" {
        operator_revenue::revenue(&a.db)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    } else if method == Method::GET {
        s.reports(kind, q).await?
    } else if let Some(Path(id)) = id {
        s.requeue(kind, &id).await?
    } else if kind == ReportKind::Revenue {
        s.synchronize_revenue(true).await
    } else {
        s.synchronize_measurements(true).await
    };
    Ok(([("cache-control", "no-store")], Json(value)))
}

async fn settlements(
    Operator(a): Operator,
    Extension(labels): Extension<[Cache; 2]>,
    Query(q): Query<super::super::service::operator_settlement::Query>,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    let config = Registry::load(a.demo);
    let s = OperatorRegistry {
        db: &a.db,
        config: &config,
        actor: "",
        labels: &labels[usize::from(a.demo)].messages("en").await,
        accept: "en",
    };
    Ok((
        [("cache-control", "no-store")],
        Json(s.settlements(q).await?),
    ))
}
