use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Document, doc},
};

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

// The receipt and increments are written together so a lost acknowledgement is safe to retry.
pub async fn apply_menu_change(
    db: &Database,
    user: &str,
    workspace: Option<&str>,
    source: &str,
    revision: i64,
    deltas: &Document,
) -> Result<(), StatusCode> {
    if user.is_empty()
        || source.is_empty()
        || source.len() > 100
        || !source
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        || revision < 1
        || deltas.is_empty()
        || deltas.len() > 64
    {
        return Err(STORAGE);
    }
    let receipt = format!("menuCounterVersions.{source}");
    let mut filter = doc! {"userId":user,"workspaceGroupId":workspace};
    if revision == 1 {
        filter.insert(&receipt, doc! {"$exists":false});
    } else {
        filter.insert(&receipt, revision - 1);
    }
    let mut increments = Document::new();
    for (k, v) in deltas {
        if k.len() > 64
            || !k.starts_with(|c: char| c.is_ascii_alphabetic())
            || !k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Err(STORAGE);
        }
        increments.insert(format!("menuCounters.{k}"), v.clone());
    }
    let users = db.collection::<Document>("users");
    let update = doc! {"$set":{&receipt:revision},"$inc":increments};
    let result = users
        .update_one(filter.clone(), update)
        .await
        .map_err(|_| STORAGE)?;
    if result.matched_count == 0 {
        filter.insert(&receipt, doc! {"$gte":revision});
        users
            .find_one(filter)
            .projection(doc! {"_id":1})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(STORAGE)?;
    }
    Ok(())
}
