use super::service::admin_telemetry::{ProjectionSignal, signal_projection_inputs};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use myscoutee_base::common::{
    bootstrap::{Databases, Error},
    transport::{Binding, Principal, Remote, endpoint},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

pub const TELEMETRY: Binding = Binding {
    name: "operational-telemetry",
    credential: "COMMAND_TOKEN",
};
const PATH: &str = "/_internal/v1/administration/operational-telemetry/projection-inputs";
#[derive(Serialize, Deserialize)]
struct Command {
    signal: ProjectionSignal,
}
#[derive(Serialize, Deserialize)]
struct Receipt {
    handled: bool,
}

pub async fn send_signal(remote: Remote<'_>, signal: ProjectionSignal) -> Result<(), Error> {
    if !signal.valid() {
        return Err("invalid projection signal".into());
    }
    let result: Receipt = remote
        .post(
            PATH,
            "operational-telemetry.projection-inputs",
            65536,
            16384,
            &Command { signal },
        )
        .await?;
    if !result.handled {
        return Err("unconfirmed projection signal".into());
    }
    Ok(())
}
async fn receive(
    State(db): State<Databases>,
    Extension(p): Extension<Principal>,
    input: Result<Json<Command>, JsonRejection>,
) -> Response {
    match input {
        Ok(Json(q)) if q.signal.valid() => endpoint(
            signal_projection_inputs(p.mode.database(&db), &q.signal)
                .await
                .map(|_| Receipt { handled: true }),
            "TELEMETRY_OUTCOME_UNKNOWN",
        ),
        _ => (
            StatusCode::BAD_REQUEST,
            Json(json!({"code":"INVALID_REQUEST"})),
        )
            .into_response(),
    }
}
pub fn routes(db: &Databases) -> Result<Router, Error> {
    TELEMETRY.protect(
        Router::new()
            .route(PATH, post(receive))
            .layer(DefaultBodyLimit::max(65536))
            .with_state(db.clone()),
    )
}
