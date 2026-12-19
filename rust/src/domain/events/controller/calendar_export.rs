use crate::domain::events::service::calendar_export;
use axum::{
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use myscoutee_base::domain::accounts::auth::Authenticated;
use time::OffsetDateTime;
pub(super) async fn export_calendar(a: Authenticated) -> Result<Response, StatusCode> {
    let user = a.principal.user.as_ref().ok_or(StatusCode::UNAUTHORIZED)?;
    let actor = user.get_str("userId").unwrap_or_default().trim();
    if actor.is_empty() || actor == "anonymousUser" {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let body = calendar_export::export_calendar(&a.db, user, OffsetDateTime::now_utc()).await?;
    let cache = (header::CACHE_CONTROL, "private, no-store");
    if body.is_empty() {
        return Ok((StatusCode::NO_CONTENT, [cache]).into_response());
    }
    Ok((
        [
            cache,
            (header::CONTENT_TYPE, "text/calendar;charset=UTF-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"myscoutee-calendar.ics\"",
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        body,
    )
        .into_response())
}
