use futures_util::{TryStreamExt, future::BoxFuture};
use mongodb::{
    Database,
    bson::{Document, doc},
};
use reqwest::Url;
use serde_json::{Value, json};
use std::collections::HashSet;

pub fn available_providers(db: Database) -> BoxFuture<'static, Result<Vec<Value>, String>> {
    Box::pin(async move {
        let failed = |_| "Unable to read payment providers.".to_string();
        let mut cursor = db
            .collection::<Document>("paymentProviders")
            .find(doc! {"enabled":true})
            .sort(doc! {"sortOrder":1,"label":1,"_id":1})
            .await
            .map_err(failed)?;
        let mut seen = HashSet::new();
        let mut providers = Vec::new();
        while let Some(row) = cursor.try_next().await.map_err(failed)? {
            let provider = payment_provider(&row)?;
            let id = provider["id"].as_str().unwrap();
            if !matches!(id, "stripe" | "barion") {
                return Err(format!(
                    "Enabled payment provider '{id}' has no registered PaymentProcessor."
                ));
            }
            seen.insert(id.to_string());
            providers.push(provider);
        }
        let missing: Vec<_> = ["barion", "stripe"]
            .into_iter()
            .filter(|id| !seen.contains(*id))
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "Registered PaymentProcessor implementations are missing from the enabled Mongo payment-provider catalog: [{}].",
                missing.join(", ")
            ));
        }
        Ok(providers)
    })
}

fn payment_provider(row: &Document) -> Result<Value, String> {
    let text = |key: &str| row.get_str(key).unwrap_or_default().trim();
    let id = text("_id").to_lowercase();
    let label = text("label");
    if id.is_empty() || label.is_empty() {
        return Err("Payment provider catalog contains an incomplete record.".into());
    }
    let logo = text("logoUrl");
    let alt = text("logoAlt");
    let palette = text("palette").to_lowercase();
    if !logo.is_empty() {
        let valid = if logo.starts_with("assets/") || logo.starts_with("/assets/") {
            !percent_encoding::percent_decode_str(logo)
                .decode_utf8_lossy()
                .split('/')
                .any(|part| part == "..")
        } else {
            Url::parse(logo).is_ok_and(|url| {
                url.scheme() == "https"
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
            })
        };
        if !valid
            || logo.encode_utf16().count() > 2048
            || logo.contains(['\\', '?', '#', ' '])
            || logo.chars().any(char::is_control)
        {
            return Err("Payment provider catalog contains invalid logoUrl.".into());
        }
    }
    if alt.encode_utf16().count() > 160 || alt.chars().any(char::is_control) {
        return Err("Payment provider catalog contains invalid logoAlt.".into());
    }
    if !palette.is_empty()&&!"slate blue sky cyan teal green mint violet purple pink rose red orange amber gold brown".split_whitespace().any(|p|p==palette){
  return Err("Payment provider catalog contains invalid palette.".into())
 }
    Ok(
        json!({"id":id,"label":label,"logoUrl":(!logo.is_empty()).then_some(logo),
 "logoAlt":(!alt.is_empty()).then_some(alt),"palette":(!palette.is_empty()).then_some(palette)}),
    )
}
