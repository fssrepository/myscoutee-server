use super::{
    case_participants::membership,
    community_access::{admin, member_groups},
    community_case_counter_work::{CASES, text},
    community_case_items::case_items,
};
use crate::domain::groups::api::base_groups::BASE_IDS;
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    options::FindOptions,
};
use myscoutee_base::{
    common::{mongo_id, parse_exact_instant},
    domain::accounts::count,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) const TYPES: [&str; 6] = [
    "fault",
    "maintenance",
    "meter-replacement",
    "chimney-sweep",
    "renovation",
    "other",
];
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const BAD: StatusCode = StatusCode::BAD_REQUEST;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Query {
    #[serde(rename = "userId")]
    pub(crate) _user_id: String,
    pub(crate) status: Option<String>,
    pub(crate) case_type: Option<String>,
    pub(crate) page_size: Option<String>,
    pub(crate) cursor: Option<String>,
    pub(crate) range_start: Option<String>,
    pub(crate) range_end: Option<String>,
}

pub(super) fn case_page(
    cursor: Option<&str>,
    size: Option<&str>,
) -> Result<(i64, i64), StatusCode> {
    let page = cursor
        .filter(|v| !v.trim().is_empty())
        .unwrap_or("0")
        .parse::<i32>()
        .map_err(|_| BAD)?;
    if !(0..=1000000).contains(&page) {
        return Err(BAD);
    }
    let size = size
        .filter(|v| !v.is_empty())
        .unwrap_or("20")
        .parse::<i32>()
        .map_err(|_| BAD)?;
    Ok((page.into(), size.clamp(1, 50).into()))
}
fn calendar(start: Option<&str>, end: Option<&str>) -> Result<Document, StatusCode> {
    let parse = |v: Option<&str>| {
        parse_exact_instant(&format!("{}T00:00:00Z", v.ok_or(BAD)?))
            .map(|d| d.date())
            .ok_or(BAD)
    };
    let (start, end) = (parse(start)?, parse(end)?);
    if !(0..=92).contains(&(end - start).whole_days()) {
        return Err(BAD);
    }
    let from = format!("{start}T00:00:00Z");
    let to = format!("{}T00:00:00Z", end.next_day().ok_or(BAD)?);
    Ok(
        doc! {"$elemMatch":{"status":{"$ne":"deleted"},"startAtIso":{"$ne":null,"$lt":to},"$or":[{"endAtIso":{"$gt":&from}},{"endAtIso":null,"startAtIso":{"$gte":&from}}]}},
    )
}
pub async fn page(db: &Database, actor: &str, q: Query) -> Result<Value, StatusCode> {
    let statuses = match q
        .status
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or("active")
    {
        "active" => vec!["open", "in-progress"],
        s @ ("open" | "in-progress" | "completed" | "cancelled" | "trash") => vec![s],
        _ => return Err(BAD),
    };
    let types = match q.case_type.as_deref().filter(|v| !v.trim().is_empty()) {
        None => TYPES.to_vec(),
        Some(t) if TYPES.contains(&t) => vec![t],
        _ => return Err(BAD),
    };
    let (page, limit) = case_page(q.cursor.as_deref(), q.page_size.as_deref())?;
    let mut opts = FindOptions::default();
    let mut filter = doc! {"baseGroupId":BASE_IDS[1],"status":{"$in":statuses.clone()},"caseType":{"$in":types.clone()}};
    let ranged = q.range_start.is_some() || q.range_end.is_some();
    if ranged {
        filter.insert(
            "boardTasks",
            calendar(q.range_start.as_deref(), q.range_end.as_deref())?,
        );
    } else {
        opts.sort = Some(doc! {"updatedAtIso":-1,"_id":1});
        opts.limit = Some(limit);
        if page > 0 {
            opts.skip = Some((page * limit) as u64);
        }
    }
    let groups = member_groups(db, actor, true).await.map_err(|_| STORAGE)?;
    filter.insert(
        "$or",
        vec![
            doc! {"participantAccountIds":actor},
            doc! {"communityId":{"$in":groups}},
        ],
    );
    let rows: Vec<Document> = db
        .collection::<Document>(CASES)
        .find(filter)
        .with_options(opts)
        .await
        .map_err(|_| STORAGE)?
        .try_collect()
        .await
        .map_err(|_| STORAGE)?;
    let (items, menu) = case_items(db, actor, &rows, true)
        .await
        .map_err(|_| STORAGE)?;
    let mut counters = BTreeMap::new();
    counters.insert("total".to_owned(), count(&menu, "communityCases"));
    for key in menu.keys() {
        if let Some((s, t)) = key
            .strip_prefix("communityCase_")
            .and_then(|v| v.split_once("__"))
        {
            counters.insert(format!("{s}:{t}").replace('_', "-"), count(&menu, key));
        }
    }
    let mut total = 0;
    let mut next = None;
    if ranged {
        total = rows.len() as i64;
    } else {
        for s in statuses {
            for t in &types {
                total += counters
                    .get(&format!("{s}:{t}"))
                    .copied()
                    .unwrap_or_default();
            }
        }
        if (page + 1) * limit < total {
            next = Some((page + 1).to_string())
        }
    }
    Ok(json!({"items":items,"total":total,"nextCursor":next,"context":counters}))
}

pub(super) async fn visible(db: &Database, actor: &str, id: &str) -> Result<Document, StatusCode> {
    let row = db
        .collection::<Document>(CASES)
        .find_one(doc! {"_id":mongo_id::value(id),"baseGroupId":BASE_IDS[1]})
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if text(&row, "ownerAccountId") == actor
        || membership(&row, actor).0.is_some_and(|s| s != "removed")
        || admin(db, text(&row, "communityId"), actor)
            .await
            .map_err(|_| STORAGE)?
    {
        Ok(row)
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}
pub async fn detail(db: &Database, actor: &str, id: &str, read: bool) -> Result<Value, StatusCode> {
    let mut row = visible(db, actor, id).await?;
    if read {
        db.collection::<Document>(CASES)
            .update_one(
                doc! {"_id":mongo_id::value(id),"attentionAccountIds":actor},
                doc! {"$pull":{"attentionAccountIds":actor},"$inc":{"version":0}},
            )
            .await
            .map_err(|_| STORAGE)?;
        row = visible(db, actor, id).await?;
    }
    detail_item(db, actor, row).await
}
pub(crate) async fn detail_item(
    db: &Database,
    actor: &str,
    row: Document,
) -> Result<Value, StatusCode> {
    case_items(db, actor, &[row], false)
        .await
        .map_err(|_| STORAGE)?
        .0
        .pop()
        .ok_or(StatusCode::NOT_FOUND)
}
