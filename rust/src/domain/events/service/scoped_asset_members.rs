use super::activities_members::{member_id, status, text};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::common::{first_non_blank, iso, sortable_date};
use std::collections::HashMap;
use time::OffsetDateTime;

// Writes require the explicit manager. The list also displays the assignment owner.
pub(crate) async fn manager(db: &Database, id: &str, event: &str, stage: &str) -> Result<String> {
    resolve_manager(db, id, event, stage, false).await
}
async fn resolve_manager(
    db: &Database,
    id: &str,
    event: &str,
    stage: &str,
    display_fallback: bool,
) -> Result<String> {
    let mut rows = db
        .collection::<Document>("activityResources")
        .find(doc! {"ownerId":event,"subEventId":stage,"status":{"$ne":"D"}})
        .projection(doc! {"assetSettingsByType":1,"assetAssignmentIds":1,"assetOwnerUserId":1})
        .await?;
    while let Some(row) = rows.try_next().await? {
        if let Ok(settings) = row.get_document("assetSettingsByType") {
            for group in settings.values().filter_map(Bson::as_document) {
                if let Ok(entry) = group.get_document(id) {
                    let uid = text(entry, "addedByUserId");
                    if !uid.is_empty() {
                        return Ok(uid.to_owned());
                    }
                }
            }
        }
        if !display_fallback {
            continue;
        }
        let uid = text(&row, "assetOwnerUserId");
        if !uid.is_empty()
            && row.get_document("assetAssignmentIds").is_ok_and(|groups| {
                groups
                    .values()
                    .filter_map(Bson::as_array)
                    .flatten()
                    .any(|a| a.as_str().is_some_and(|s| s.trim() == id))
            })
        {
            return Ok(uid.to_owned());
        }
    }
    Ok(String::new())
}

pub(super) async fn scoped(
    db: &Database,
    id: &str,
    event: &str,
    stage: &str,
    request: &str,
    pending: bool,
    rows: Vec<Document>,
) -> Result<Vec<Document>> {
    let mut events = vec![event];
    if let Some((base, _)) = event.split_once(":slot:")
        && !base.is_empty()
        && !event.contains(&format!(":{stage}:"))
    {
        events.push(base)
    }
    let mut conditions = vec![
        doc! {"$in":["$$request.booking.eventId",events]},
        doc! {"$eq":["$$request.booking.subEventId",stage]},
        doc! {"$ne":["$$request.status","D"]},
        doc! {"$ne":["$$request.status","deleted"]},
    ];
    if !request.is_empty() {
        conditions.push(doc! {"$eq":["$$request._id",request]})
    }
    if pending {
        conditions.push(doc! {"$eq":["$$request.status","pending"]})
    }
    let selected = doc! {"$filter":{"input":{"$ifNull":["$requests",[]]},"as":"request","cond":{"$and":conditions}}};
    let mut cursor=db.collection::<Document>("assets").aggregate([
 doc!{"$match":{"assetId":id}},doc!{"$project":{"requests":selected,"ownerUserId":1,"ownerReleasedAtIso":1,"updatedDate":1,"createdDate":1,"title":1,"city":1}}
 ]).await?;
    let Some(asset) = cursor.try_next().await? else {
        return Ok(vec![]);
    };
    scoped_roster(db, &asset, id, event, stage, request, pending, &rows).await
}

pub(super) async fn scoped_roster(
    db: &Database,
    asset: &Document,
    id: &str,
    event: &str,
    stage: &str,
    request: &str,
    pending: bool,
    rows: &[Document],
) -> Result<Vec<Document>> {
    let manager = resolve_manager(db, id, event, stage, true).await?;
    let owner = text(&asset, "ownerUserId");
    let mut users = HashMap::<&str, &Document>::new();
    for row in rows {
        let user = text(&row, "userId");
        if users.get(user).is_none_or(|old| {
            sortable_date(text(&row, "updatedDate")) >= sortable_date(text(old, "updatedDate"))
        }) {
            users.insert(user, row);
        }
    }
    let mut result = vec![];
    let now = iso(OffsetDateTime::now_utc());
    if request.is_empty()
        && !pending
        && !owner.is_empty()
        && owner == manager
        && text(&asset, "ownerReleasedAtIso").is_empty()
    {
        let action = first_non_blank([
            text(&asset, "updatedDate"),
            text(&asset, "createdDate"),
            &now,
        ])
        .unwrap();
        let place =
            first_non_blank([text(&asset, "city"), text(&asset, "title")]).unwrap_or_default();
        result.push(doc!{"syncKey":format!("asset-scope-owner:{id}:{event}:{stage}"),"ownerType":"asset","ownerId":id,"userId":owner,"role":"Manager","status":"accepted","organizerOnly":users.get(owner).is_some_and(|u|u.get_bool("organizerOnly")==Ok(true)),"actionAtIso":action,"metAtIso":action,"metWhere":place});
    }
    let empty = Document::new();
    for r in asset
        .get_array("requests")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
    {
        let uid = text(r, "userId");
        if uid.is_empty() || uid == owner {
            continue;
        }
        let stored = users.get(uid).copied().unwrap_or(&empty);
        let state = status(r);
        let managed = state == "accepted"
            && status(stored) == "accepted"
            && matches!(text(stored, "role"), "Admin" | "Manager");
        let role = if managed || uid == manager {
            "Manager"
        } else {
            "Member"
        };
        let requested = first_non_blank([text(r, "requestedAtIso"), &now]).unwrap();
        let action = if managed {
            first_non_blank([text(stored, "actionAtIso"), requested]).unwrap()
        } else {
            requested
        };
        let key = member_id(r);
        let key = if key.is_empty() && !text(r, "id").is_empty() {
            text(r, "id").to_owned()
        } else if key.is_empty() {
            format!("asset-scope-request:{id}:{uid}")
        } else {
            key
        };
        let mut m = doc! {"syncKey":key,"ownerType":"asset","ownerId":id,"userId":uid,"role":role,"status":state,"organizerOnly":stored.get_bool("organizerOnly")==Ok(true),"actionAtIso":action,"metAtIso":action,"metWhere":text(&asset,"title")};
        if managed {
            m.insert(
                "updatedDate",
                first_non_blank([text(stored, "updatedDate"), action]).unwrap(),
            );
            m.insert(
                "managerGrantedByUserId",
                text(stored, "managerGrantedByUserId"),
            );
        }
        if state == "pending" {
            let borrow = text(r, "requestKind").eq_ignore_ascii_case("borrow");
            m.insert("pendingSource", if borrow { "member" } else { "admin" });
            m.insert("requestKind", if borrow { "join" } else { "invite" });
        }
        result.push(m)
    }
    Ok(result)
}
