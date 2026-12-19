use crate::domain::groups::api::base_groups::BASE_IDS;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::common::mongo_id;

pub(super) fn membership<'a>(row: &'a Document, account: &str) -> (Option<&'a str>, bool) {
    let contains = |key: &str| {
        row.get_array(key)
            .is_ok_and(|v| v.iter().any(|id| id.as_str() == Some(account)))
    };
    if account.is_empty()
        || row.get_str("baseGroupId") != Ok(BASE_IDS[1])
        || !contains("participantAccountIds")
    {
        return (None, false);
    }
    let support = row
        .get_array("support")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .find(|s| s.get_str("accountId") == Ok(account));
    // Cases created before invitations existed treat participants as accepted.
    let status = row
        .get_document("memberStates")
        .and_then(|d| d.get_str(account))
        .ok()
        .or_else(|| support.and_then(|s| s.get_str("status").ok()))
        .unwrap_or("accepted");
    (Some(status), support.is_some())
}
pub fn participation(row: &Document, account: &str) -> (bool, bool) {
    let (status, support) = membership(row, account);
    if status != Some("accepted") {
        return (false, false);
    }
    let regular = !support
        || row.get_str("ownerAccountId") == Ok(account)
        || row
            .get_array("audienceAccountIds")
            .is_ok_and(|v| v.iter().any(|id| id.as_str() == Some(account)));
    (true, regular)
}
pub fn includes(row: &Document, account: &str, offer: &str) -> bool {
    let (active, regular) = participation(row, account);
    if !active {
        return false;
    }
    let contains = |key: &str| {
        row.get_array(key)
            .is_ok_and(|v| v.iter().any(|id| id.as_str() == Some(account)))
    };
    if offer.is_empty() {
        return regular || contains("chatAccountIds");
    }
    row.get_array("offers")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .find(|r| r.get_str("id") == Ok(offer) || r.get_str("_id") == Ok(offer))
        .is_some_and(|r| regular || r.get_str("providerAccountId") == Ok(account))
}
pub async fn participant(db: &Database, id: &str, account: &str, offer: &str) -> Result<bool> {
    let row = conversation(db, id).await?;
    Ok(row.is_some_and(|r| includes(&r, account, offer)))
}

pub async fn conversation(db: &Database, id: &str) -> Result<Option<Document>> {
    db.collection::<Document>("serviceCases")
        .find_one(doc! {"_id":mongo_id::value(id)})
        .await
}
