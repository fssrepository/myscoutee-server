use axum::http::StatusCode;
use mongodb::{
    bson::{Bson, Document, doc},
    options::ReturnDocument,
};
use myscoutee_base::domain::{
    accounts::{
        auth::Authenticated,
        service::profile_status_work::{StatusObserver, deliver_status},
    },
    chat::mapper::chat::{nullable, text},
};
use uuid::Uuid;

// Persist the prior visibility, new status and pending support message together.
pub async fn moderate(
    a: &Authenticated,
    u: &Document,
    block: bool,
    notice: Option<Document>,
    observer: &StatusObserver,
) -> Result<bool, StatusCode> {
    let current = text(u, "profileStatus");
    if block == (current == "blocked") {
        return Ok(false);
    }
    let mut filter = doc! {"_id":u.get("_id"),"workspaceGroupId":u.get("workspaceGroupId"),"profileStatus":u.get("profileStatus")};
    let mut fields = doc! {"profileStatusWork":Uuid::new_v4().to_string()};
    let mut update = Document::new();
    if block {
        fields.insert("profileStatus", "blocked");
        fields.insert(
            "previousProfileStatus",
            nullable(current).unwrap_or("public"),
        );
        if let Some(mut item) = notice {
            if u.get_array("profileSupportWork")
                .is_ok_and(|items| items.len() >= 100)
            {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
            item.insert("id", format!("profile-block:{}", Uuid::new_v4()));
            if matches!(u.get("profileSupportWork"), None | Some(Bson::Null)) {
                filter.insert("profileSupportWork", Bson::Null);
                fields.insert("profileSupportWork", vec![item]);
            } else {
                filter.insert("profileSupportWork.99", doc! {"$exists":false});
                update.insert("$push", doc! {"profileSupportWork":item});
            }
        }
    } else {
        let previous = match text(u, "previousProfileStatus") {
            "" | "blocked" => "public",
            s => s,
        };
        fields.insert("profileStatus", previous);
        update.insert("$unset", doc! {"previousProfileStatus":1});
    }
    update.insert("$set", fields);
    let saved =
        a.db.collection::<Document>("users")
            .find_one_and_update(filter, update)
            .return_document(ReturnDocument::After)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            .ok_or(StatusCode::CONFLICT)?;
    deliver_status(&a.db, a.demo, &saved, Some(observer)).await;
    Ok(true)
}
