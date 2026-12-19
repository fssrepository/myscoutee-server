use super::asset_tickets::text;
use super::assets::{AssetAudience, asset_account, asset_card, asset_number};
use crate::domain::{
    assets::dto::assets_dtos::{Asset, AssetExplorePage, AssetExploreQuery},
    payments::service::event_checkout_basket::load_card_states,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::{Error, Result},
};
use myscoutee_base::domain::accounts::{
    FriendshipReads, count, service::friendship_facts::FriendshipFacts,
};
use time::OffsetDateTime;

async fn visible_asset_query(
    db: &Database,
    viewer: &str,
    q: &AssetExploreQuery,
) -> Result<Option<Document>> {
    let kind = q.r#type.trim();
    if viewer.is_empty() || !super::asset_document::valid_asset_type(kind) {
        return Ok(None);
    }
    let friends = FriendshipFacts(db)
        .load_friend_ids(viewer)
        .await
        .map_err(|e| Error::custom(e.to_string()))?;
    let mut scope = vec![doc! {"visibility":{"$in":[Bson::Null,"","Public"]}}];
    if !friends.is_empty() {
        scope.push(doc!{"visibility":"Friends only","ownerUserId":{"$in":friends.into_iter().collect::<Vec<_>>()}})
    }
    let mut filter =
        doc! {"type":kind,"ownerUserId":{"$ne":viewer},"status":{"$in":["A","active"]},"$or":scope};
    if !q.category.trim().is_empty() {
        filter.insert("category", q.category.trim());
    }
    Ok(Some(filter))
}
async fn asset_cards(db: &Database, viewer: &str, rows: &[Document]) -> Result<Vec<Asset>> {
    let audience = AssetAudience::load(db, rows, viewer).await?;
    let now = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000000) as i64;
    rows.iter()
        .filter(|row| !text(row, "assetId").is_empty())
        .map(|row| audience.detail(row, viewer, now).map(asset_card))
        .collect()
}

pub async fn query_visible_assets(
    db: &Database,
    user: &Document,
    q: &AssetExploreQuery,
) -> Result<Vec<Asset>> {
    let viewer = asset_account(user);
    let Some(filter) = visible_asset_query(db, viewer, q).await? else {
        return Ok(vec![]);
    };
    let profile = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":viewer})
        .projection(doc! {"affinity":1})
        .await?;
    let affinity = profile
        .as_ref()
        .and_then(|u| asset_number(u, "affinity"))
        .unwrap_or_default()
        .max(0.0);
    let mut rows: Vec<Document> = db
        .collection("assets")
        .find(filter)
        .await?
        .try_collect()
        .await?;
    let score = |r: &Document| {
        let value = asset_number(r, "affinity").unwrap_or_default();
        let boost = asset_number(r, "boost").unwrap_or_default();
        if affinity > 0.0 && value > 0.0 {
            boost - (affinity - value).abs() / 10000.0
        } else {
            boost + value / 10000.0
        }
    };
    rows.sort_by(|a, b| {
        score(b)
            .total_cmp(&score(a))
            .then_with(|| text(a, "title").cmp(text(b, "title")))
            .then_with(|| text(a, "assetId").cmp(text(b, "assetId")))
    });
    asset_cards(db, viewer, &rows).await
}

fn numeric_expression(input: &str, fallback: i32) -> Document {
    doc! {"$convert":{"input":input,"to":"double","onError":fallback,"onNull":fallback}}
}
fn available_quantity(start: &str, end: &str) -> Document {
    let fallback = doc! {"$cond":[{"$eq":["$type","Supplies"]},{"$max":[1,numeric_expression("$capacityTotal",0)]},1]};
    let present = doc! {"$ne":[{"$type":"$quantity"},"missing"]};
    let total = doc! {"$cond":[present,numeric_expression("$quantity",0),fallback]};
    let mut reserved = doc! {"$literal":0};
    if !start.is_empty() && !end.is_empty() {
        let pred = doc! {"$and":[
        {"$ne":["$$request.status","D"]},{"$ne":["$$request.status","deleted"]},
        {"$or":[{"$eq":["$$request.status","accepted"]},{"$eq":["$$request.requestKind","manual"]},{"$and":[{"$eq":["$$request.status","pending"]},{"$eq":["$$request.requestKind","borrow"]}]}]},
        {"$ne":["$$request.booking.inventoryApplied",true]},
        {"$lt":["$$request.booking.startAtIso",{"$literal":end}]},
        {"$lt":[{"$literal":start},"$$request.booking.endAtIso"]}
        ]};
        let requests =
            doc! {"$filter":{"input":{"$ifNull":["$requests",[]]},"as":"request","cond":pred}};
        let quantity = doc! {"$max":[1,numeric_expression("$$request.booking.quantity",1)]};
        reserved = doc! {"$sum":{"$map":{"input":requests,"as":"request","in":quantity}}};
    }
    doc! {"$max":[0,{"$subtract":[total,reserved]}]}
}

fn asset_explore_pipeline(
    filter: Document,
    q: &AssetExploreQuery,
    start: i64,
    size: i32,
) -> Vec<Document> {
    let mut sort = match q.order.trim() {
        "lowest-price" => doc! {"assetExplorePrice":1,"assetExploreAvailability":-1},
        "fewest-policies" => doc! {"assetExplorePolicyCount":1,"assetExploreAvailability":-1},
        _ => doc! {"assetExploreAvailability":-1,"assetExplorePrice":1},
    };
    for k in ["title", "ownerUserId", "assetId"] {
        sort.insert(k, 1);
    }
    let sort_field = if q.order.trim() == "fewest-policies" {
        doc! {"assetExplorePolicyCount":{"$cond":[{"$eq":["$policiesEnabled",true]},{"$size":{"$ifNull":["$policies",[]]}},0]}}
    } else {
        doc! {"assetExplorePrice":numeric_expression("$pricing.basePrice",0)}
    };
    vec![
        doc! {"$match":filter},
        doc! {"$addFields":{"assetExploreAvailability":available_quantity(q.start_at_iso.trim(),q.end_at_iso.trim())}},
        doc! {"$match":{"assetExploreAvailability":{"$gt":0}}},
        doc! {"$facet":{
            "metadata":[{"$count":"total"}],
            "items":[{"$addFields":sort_field},{"$sort":sort},{"$skip":start},{"$limit":size}]
        }},
    ]
}

pub async fn query_visible_assets_page(
    db: &Database,
    user: &Document,
    q: &AssetExploreQuery,
) -> Result<AssetExplorePage> {
    let viewer = asset_account(user);
    let Some(filter) = visible_asset_query(db, viewer, q).await? else {
        return Ok(AssetExplorePage::default());
    };
    let size = q.page_size.unwrap_or(20).clamp(1, 100);
    let start = q
        .cursor
        .trim()
        .parse::<i32>()
        .map(|n| i64::from(n.max(0)))
        .unwrap_or_else(|_| i64::from(q.page.unwrap_or_default().max(0)) * i64::from(size));
    let Some(batch) = db
        .collection::<Document>("assets")
        .aggregate(asset_explore_pipeline(filter, q, start, size))
        .await?
        .try_next()
        .await?
    else {
        return Ok(AssetExplorePage::default());
    };
    let total = batch
        .get_array("metadata")
        .ok()
        .and_then(|m| m.first())
        .and_then(Bson::as_document)
        .map_or(0, |m| count(m, "total"));
    let rows: Vec<_> = batch
        .get_array("items")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .cloned()
        .collect();
    let next = start + rows.len() as i64;
    let items = asset_cards(db, viewer, &rows).await?;
    let ids: Vec<_> = items.iter().map(|v| v.id.clone()).collect();
    let states = load_card_states(db, viewer, &ids).await?;
    Ok(AssetExplorePage {
        items,
        total,
        next_cursor: (next < total).then(|| next.to_string()),
        checkout_result_states: states.results,
    })
}
