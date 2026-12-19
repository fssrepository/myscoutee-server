use crate::domain::affinity::service::rating_directory::has_positive_campaign_rating;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::mongo_id,
    domain::chat::mapper::chat::{nullable, text},
};

pub async fn organizer_contact(
    db: &Database,
    id: &str,
    viewer: &str,
    workspace: &str,
) -> Result<Option<(Document, bool)>> {
    let Some(row)=db.collection::<Document>("campaigns").find_one(doc!{"_id":mongo_id::value(id),"status":"published","workspaceGroupId":nullable(workspace),"ownerUserId":{"$ne":viewer}}).projection(doc!{"title":1,"ownerUserId":1}).await? else{return Ok(None)};
    let positive = has_positive_campaign_rating(db, id, viewer, text(&row, "ownerUserId")).await?;
    Ok(Some((row, positive)))
}
