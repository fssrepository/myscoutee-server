use mongodb::{
    Database,
    bson::{Document, doc},
    error::{ErrorKind, Result, WriteFailure},
};

fn asset_member_snapshot(current: &Document) -> Document {
    doc! {"_id":current.get("_id"),"updatedDate":current.get("updatedDate"),"role":current.get("role"),"status":current.get("status")}
}
pub async fn promote_asset_member(
    db: &Database,
    current: Option<&Document>,
    asset: &str,
    target: &str,
    actor: &str,
    now: &str,
) -> Result<Option<Document>> {
    let members = db.collection::<Document>("activityMembers");
    let mut member = doc! {"ownerType":"asset","ownerId":asset,"userId":target,"role":"Manager","status":"accepted","managerGrantedByUserId":actor,"actionAtIso":now,"updatedDate":now,"updatedUser":actor};
    if let Some(row) = current {
        let update = doc! {"$set":&member,"$unset":{"pendingSource":"","requestKind":"","invitedByUserId":""}};
        if members
            .update_one(asset_member_snapshot(row), update)
            .await?
            .matched_count
            == 0
        {
            return Ok(None);
        }
    } else {
        member.insert("syncKey", uuid::Uuid::new_v4().to_string());
        member.insert("createdDate", now);
        member.insert("createdUser", actor);
        if let Err(e) = members.insert_one(&member).await {
            if matches!(e.kind.as_ref(),ErrorKind::Write(WriteFailure::WriteError(w)) if w.code==11000)
            {
                return Ok(None);
            }
            return Err(e);
        }
    }
    Ok(Some(member))
}
pub async fn delete_asset_member(db: &Database, current: &Document) -> Result<bool> {
    let mut filter = asset_member_snapshot(current);
    filter.insert(
        "managerGrantedByUserId",
        current.get("managerGrantedByUserId"),
    );
    Ok(db
        .collection::<Document>("activityMembers")
        .delete_one(filter)
        .await?
        .deleted_count
        == 1)
}
