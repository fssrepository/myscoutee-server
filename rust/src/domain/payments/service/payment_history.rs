use super::{
    event_checkout_basket::text,
    payment::{PaymentError, payment_amount, payment_id},
    payment_euro::{number, summary},
    payment_refund_calculator::{RefundPreview, payment_refund_preview},
    saved_payment_methods::{saved_card, user_card},
};
use crate::common::dto::shared_dtos::PricingCancellationPolicy;
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{self, Bson, Document, doc},
};
use myscoutee_base::common::{first_non_blank, mongo_id::value};
use serde_json::{Value, json};
use std::collections::HashMap;
use time::OffsetDateTime;
type History<T> = Result<T, PaymentError>;

fn history_filter(uid: &str, direction: &str, other: &str) -> Document {
    let mut payer = doc! {"userId":uid};
    let mut recipient = doc! {"recipientUserId":uid,"userId":{"$ne":uid}};
    if !other.is_empty() {
        payer.insert("recipientUserId", other);
        recipient.insert("userId", other);
    }
    if direction != "all" {
        let (expense, income) = if direction == "income" {
            ("$eq", "$ne")
        } else {
            ("$ne", "$eq")
        };
        payer.insert("auditKind", doc! {expense:"refund"});
        recipient.insert("auditKind", doc! {income:"refund"});
    }
    if other == uid {
        payer
    } else {
        doc! {"$or":[payer,recipient]}
    }
}
pub async fn payment_history(
    db: &Database,
    uid: &str,
    method: &str,
    direction: &str,
    other: &str,
    page: i32,
    size: i32,
) -> History<Value> {
    let mut query = if !method.is_empty() {
        user_card(db, uid, method, false).await?;
        doc! {"userId":uid,"paymentMethodId":method.trim()}
    } else {
        let direction = if direction.is_empty() {
            "all".to_owned()
        } else {
            direction.trim().to_ascii_lowercase()
        };
        if !matches!(direction.as_str(), "all" | "expenses" | "income") {
            return Err(StatusCode::BAD_REQUEST.into());
        }
        history_filter(uid, &direction, other.trim())
    };
    let size = size.clamp(1, 50);
    let page = page.max(0);
    let start = page.saturating_mul(size);
    let payments = db.collection::<Document>("payments");
    let sort = doc! {"createdDate":-1,"_id":1};
    // Preserve the numbered Java pages. Only IDs participate in selection, with one query for total and page.
    let pipeline = vec![
        doc! {"$match":query.clone()},
        doc! {"$sort":sort.clone()},
        doc! {"$facet":{
        "count":[{"$count":"total"}],
        "page":[{"$limit":i64::from(start)+i64::from(size)},{"$group":{"_id":Bson::Null,"ids":{"$push":"$_id"}}},{"$project":{"ids":{"$slice":["$ids",start,size]}}}]
        }},
    ];
    let meta = payments
        .aggregate(pipeline)
        .await?
        .try_next()
        .await?
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let first = |k: &str| meta.get_array(k).ok()?.first()?.as_document();
    let total = first("count").map_or(0, |v| number(v, "total"));
    let ids = first("page")
        .and_then(|v| v.get_array("ids").ok())
        .cloned()
        .unwrap_or_default();
    let rows = if ids.is_empty() {
        vec![]
    } else {
        query.insert("_id", doc! {"$in":ids});
        payments.find(query).sort(sort).await?.try_collect().await?
    };
    let mut result = history_response(db, uid, &rows).await?;
    result["total"] = json!(total);
    result["nextCursor"] = json!(
        (i64::from(start) + (rows.len() as i64) < total).then(|| (i64::from(page) + 1).to_string())
    );
    Ok(result)
}
pub(super) async fn history_mutation(
    db: &Database,
    uid: &str,
    payment: Document,
) -> History<Value> {
    let mut rows = vec![payment];
    let row = &rows[0];
    let id = text(row, "supersedesPaymentId");
    if text(row, "auditKind") == "refund"
        && !id.is_empty()
        && let Some(original) = db
            .collection::<Document>("payments")
            .find_one(doc! {"_id":value(id)})
            .await?
        && (text(&original, "userId") == uid || text(&original, "recipientUserId") == uid)
    {
        rows.push(original);
    }
    let mut result = history_response(db, uid, &rows).await?;
    result["item"] = result["items"][0].clone();
    Ok(result)
}
async fn history_response(db: &Database, uid: &str, rows: &[Document]) -> History<Value> {
    let items = history_items(db, uid, rows).await?;
    let user = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":uid})
        .projection(doc! {"paymentSpentTotals":1,"paymentIncomeTotals":1,"paymentRefundsPending":1})
        .await?
        .unwrap_or_default();
    let normalized = |field: &str, spent: bool| {
        let mut totals = json!({});
        if let Ok(values) = user.get_document(field) {
            for key in values.keys() {
                let amount = payment_amount(values, key);
                if spent {
                    let code = key.trim().to_ascii_uppercase();
                    if amount > 0.
                        && code.len() == 3
                        && code.bytes().all(|c| c.is_ascii_uppercase())
                    {
                        totals[code] = json!(amount)
                    }
                } else {
                    totals[key] = json!(amount)
                }
            }
        }
        totals
    };
    let euros = summary(db, uid, false).await?;
    Ok(
        json!({"items":items,"spendingTotals":normalized("paymentSpentTotals",true),"incomeTotals":normalized("paymentIncomeTotals",false),"pendingRefundCount":number(&user,"paymentRefundsPending").max(0),"euroSummary":euros}),
    )
}

fn party<'a>(row: &'a Document, uid: &str) -> (&'a str, &'a str) {
    if text(row, "userId") == uid {
        (
            text(row, "recipientUserId"),
            text(row, "receiptRecipientName"),
        )
    } else {
        (text(row, "userId"), text(row, "receiptPayerName"))
    }
}
pub(super) fn refundable(row: &Document) -> bool {
    matches!(
        text(row, "status").to_ascii_lowercase().as_str(),
        "authorized" | "captured" | "approved" | "partially_refunded"
    )
}
async fn load_links(
    db: &Database,
    collection: &str,
    ids: Vec<Bson>,
    fields: Document,
) -> History<HashMap<String, Document>> {
    let mut result = HashMap::new();
    if !ids.is_empty() {
        let mut rows = db
            .collection::<Document>(collection)
            .find(doc! {"_id":{"$in":ids}})
            .projection(fields)
            .await?;
        while let Some(row) = rows.try_next().await? {
            result.insert(payment_id(&row), row);
        }
    }
    Ok(result)
}
pub(super) fn history_preview(row: &Document, use_stored: bool) -> History<RefundPreview> {
    let policy: Option<PricingCancellationPolicy> = row
        .get_document("cancellationPolicy")
        .ok()
        .map(|d| bson::from_document(d.clone()))
        .transpose()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(payment_refund_preview(
        row,
        policy.as_ref(),
        OffsetDateTime::now_utc(),
        use_stored,
    ))
}
pub(super) async fn payment_participants(db: &Database, ids: Vec<&str>) -> History<Vec<Document>> {
    Ok(db
        .collection::<Document>("users")
        .find(doc! {"userId":{"$in":ids},"deletedAtIso":{"$in":[Bson::Null,""]}})
        .projection(doc! {"userId":1,"name":1,"workspaceGroupId":1})
        .await?
        .try_collect()
        .await?)
}
async fn history_items(db: &Database, uid: &str, rows: &[Document]) -> History<Vec<Value>> {
    let (mut link_ids, mut card_ids, mut missing) = (vec![], vec![], vec![]);
    for row in rows {
        let (id, name) = party(row, uid);
        if !id.is_empty() && name.is_empty() {
            missing.push(id);
        }
        let card = text(row, "paymentMethodId");
        if !card.is_empty() {
            card_ids.push(value(card));
        }
        if text(row, "auditKind") != "refund" {
            link_ids.push(Bson::String(format!("refund:{}", payment_id(row))))
        } else if !text(row, "supersedesPaymentId").is_empty() {
            link_ids.push(value(text(row, "supersedesPaymentId")))
        }
    }
    let mut names = HashMap::new();
    if !missing.is_empty() {
        for user in payment_participants(db, missing).await? {
            names.insert(
                text(&user, "userId").to_owned(),
                text(&user, "name").to_owned(),
            );
        }
    }
    let links = load_links(db, "payments", link_ids, doc! {"auditKind":1,"amount":1}).await?;
    let methods = load_links(
        db,
        "savedPaymentMethods",
        card_ids,
        doc! {"providerPaymentMethodRef":0},
    )
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let id = payment_id(row);
        let owner = text(row, "userId");
        let refund = text(row, "auditKind") == "refund";
        let direction = if (uid == owner) != refund {
            "expense"
        } else {
            "income"
        };
        let request = first_non_blank([text(row, "refundRequestStatus")]).unwrap_or("none");
        let (other, receipt) = party(row, uid);
        let name = first_non_blank([receipt, names.get(other).map_or("", String::as_str)]);
        let method = methods
            .get(text(row, "paymentMethodId"))
            .filter(|m| !owner.is_empty() && text(m, "userId") == owner)
            .map(saved_card);
        let mut item = json!({"id":id,"direction":direction,"failureReason":row.get("lastGatewayError"),"createdAtIso":row.get("createdDate"),"refundRequestStatus":request,
 "canRequestRefund":false,"canApproveRefund":direction=="expense"&&refund&&request=="pending","refundPreview":null,"paymentMethod":method,"note":row.get("receiptNote"),
 "counterpartyName":name,"counterpartyUserId":first_non_blank([other]),"contextAssetId":null,"serviceContext":"event","contextEventId":row.get("sourceId")});
        for key in [
            "sourceId",
            "paymentMethodId",
            "provider",
            "status",
            "amount",
            "currency",
            "bookingStatus",
            "auditKind",
            "fulfillmentKind",
            "checkoutSessionId",
            "recipientUserId",
            "contextSubEventId",
            "refundRequestedAtIso",
        ] {
            item[key] = json!(row.get(key));
        }
        match text(row, "fulfillmentKind") {
            "cash-receipt" => {
                item["serviceContext"] = Value::Null;
                item["contextEventId"] = Value::Null;
            }
            "client" => {
                item["serviceContext"] = json!("asset");
                item["contextEventId"] = json!(row.get("contextEventId"));
                item["contextAssetId"] = json!(row.get("sourceId"));
            }
            _ => {}
        }
        if !refund || request == "pending" {
            let mut original;
            let source = if refund
                && text(row, "refundRuleId") != "event-terms-changed"
                && let Some(amount) = links
                    .get(text(row, "supersedesPaymentId"))
                    .and_then(|r| r.get("amount"))
            {
                original = row.clone();
                original.insert("amount", amount.clone());
                &original
            } else {
                row
            };
            let preview = history_preview(source, true)?;
            let linked = links
                .get(&format!("refund:{id}"))
                .is_some_and(|p| text(p, "auditKind") == "refund");
            item["canRequestRefund"] = json!(
                direction == "expense"
                    && matches!(text(row, "auditKind"), "" | "payment")
                    && refundable(row)
                    && !linked
                    && request == "none"
                    && matches!(
                        row.get("refundRequestedTargetAmount"),
                        None | Some(Bson::Null)
                    )
                    && preview.refundable_amount > 0.
            );
            item["refundPreview"] = json!(preview);
        }
        items.push(item);
    }
    Ok(items)
}
