use axum::http::StatusCode;
use reqwest::Url;
pub(super) fn validate(base: &str) -> Result<Url, StatusCode> {
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    let url = Url::parse(base.trim().trim_end_matches('/')).map_err(|_| unavailable)?;
    if !matches!(
        url.host_str(),
        Some("payment-simulator" | "localhost" | "127.0.0.1" | "[::1]")
    ) || !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(unavailable);
    }
    Ok(url)
}
