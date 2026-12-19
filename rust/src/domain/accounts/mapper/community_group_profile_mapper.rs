use mongodb::bson::Document;
use myscoutee_base::domain::accounts::count;
pub(crate) fn attention(u: &Document) -> i64 {
    let empty = Document::new();
    let a = u.get_document("activities").unwrap_or(&empty);
    let mut score = count(a, "game") + count(a, "feedback");
    if u.get_str("hostTier")
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("Admin")
    {
        let cases = a
            .get_document("chat")
            .and_then(|d| d.get_document("supportCases"))
            .unwrap_or(&empty);
        return score
            + count(a, "adminJobs")
            + count(a, "adminMetrics")
            + count(cases, "pending")
            + count(cases, "warned")
            + count(cases, "picked")
            + count(cases, "blocked");
    }
    for part in ["host", "member"] {
        if let Ok(section) = u
            .get_document("impressions")
            .and_then(|d| d.get_document(part))
            && count(section, "unreadCount") > 0
        {
            score += 1
        }
    }
    score
        + count(u, "paymentRefundsPending")
        + count(a, "chats")
        + count(a.get_document("event").unwrap_or(&empty), "all")
}

/// Only personal fields cross the admission boundary.
pub fn workspace_profile(account: &Document, id: &str) -> Document {
    use crate::domain::groups::api::base_groups::BASE_IDS;
    use mongodb::bson::{Bson, doc};
    use uuid::Uuid;
    let mut user = doc! {
    "userId":format!("group-{}",Uuid::new_v4()),"syncKey":Uuid::new_v4().to_string(),"workspaceGroupId":id,"accountUserId":account.get_str("userId").unwrap_or_default(),
    "interfaceMode":"lite","operator":false,"menuCounters":{},"menuCounterVersions":{},
    "images":[],"languages":[],"profileDetails":[],"devices":[],
    "feedbackCounterReceipts":{},"profileSupportWork":[],
    "paymentSpentTotals":{},"paymentIncomeTotals":{},"paymentAllTotals":{},
    "cashReceiptReversals":[],"contactPermissionCounterVersions":{},"contactPermissionContactVersions":{}
    };
    for field in "name initials age birthday gender city height physique languages horoscope headline about images locationCoordinates partitionKey profileDetails profileStatus status statusText completion profileFormVersion".split_whitespace(){
 if let Some(v)=account.get(field).filter(|v|!matches!(v,Bson::Null)){user.insert(field,v.clone());}
 }
    if BASE_IDS.contains(&id)
        && account
            .get_str("hostTier")
            .is_ok_and(|s| s.eq_ignore_ascii_case("Admin"))
    {
        user.insert("hostTier", "Admin");
    } else if user
        .get_str("statusText")
        .is_ok_and(|s| s.eq_ignore_ascii_case("admin workspace"))
    {
        user.insert("statusText", "");
    }
    user
}
