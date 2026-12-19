use crate::domain::{
    accounts::repository::account_menu_counter::apply_menu_change,
    groups::mapper::community_group_mapper::{bucket, text},
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::{ErrorKind, WriteFailure},
};
use myscoutee_base::common::{
    changes::{Changes, Subscription},
    receipt_id,
};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

fn revision(state: &Document) -> i64 {
    state
        .get_i64("revision")
        .or_else(|_| state.get_i32("revision").map(i64::from))
        .unwrap_or_default()
}

fn counter_state(next: &Document, previous: Option<&Document>) -> Document {
    let old = previous.and_then(|m| m.get_document("groupCounterState").ok());
    let before = old.map(|d| text(d, "bucket")).unwrap_or_default();
    let after = bucket(next);
    let rev = old.map(revision).unwrap_or_default();
    let mut state = doc! {"revision":rev};
    if !after.is_empty() {
        state.insert("bucket", after);
    }
    if old.is_some() && before == after {
        return state;
    }
    let rev = rev + 1;
    state.insert("revision", rev);
    let mut deltas = doc! {"groups_hosting":0,"groups_participation":0,"groups_invitations":0,"groups_pending":0,"groups_trash":0};
    if !before.is_empty() {
        deltas.insert(format!("groups_{before}"), -1);
    }
    if !after.is_empty() {
        deltas.insert(format!("groups_{after}"), 1);
    }
    let source = format!("group-member-{}", receipt_id(text(next, "_id")));
    state.insert(
        "pending",
        doc! {"userId":text(next,"userId"),"revision":rev,"sourceKey":source,"deltas":deltas},
    );
    state
}

async fn finish_counter(db: &Database, m: &Document) -> Result<(), StatusCode> {
    let Ok(state) = m.get_document("groupCounterState") else {
        return Ok(());
    };
    let Ok(change) = state.get_document("pending") else {
        return Ok(());
    };
    let source = text(change, "sourceKey");
    let deltas = change.get_document("deltas").map_err(|_| STORAGE)?;
    let rev = revision(state);
    apply_menu_change(db, text(m, "userId"), None, source, rev, deltas).await?;
    db.collection::<Document>("activityMembers").update_one(doc!{"_id":m.get("_id"),"groupCounterState.revision":rev,"groupCounterState.pending.sourceKey":source},doc!{"$set":{"groupCounterState.pending":null}}).await.map_err(|_|STORAGE)?;
    Ok(())
}

fn previous_identity(m: &Document) -> Document {
    let version = m
        .get_document("groupCounterState")
        .ok()
        .and_then(|d| d.get("revision"));
    doc! {"_id":m.get("_id"),"ownerType":"community","status":m.get("status"),"role":m.get("role"),"actionAtIso":m.get("actionAtIso"),"groupCounterState.revision":version}
}

pub async fn register(
    db: &Database,
    mut next: Document,
    previous: Option<&Document>,
) -> Result<Document, StatusCode> {
    if let Some(old) = previous {
        finish_counter(db, old).await?;
    }
    next.insert("groupCounterState", counter_state(&next, previous));
    let members = db.collection::<Document>("activityMembers");
    if let Some(old) = previous {
        let result = members
            .replace_one(previous_identity(old), &next)
            .await
            .map_err(|_| STORAGE)?;
        if result.matched_count == 0 {
            return Err(StatusCode::CONFLICT);
        }
    } else if let Err(e) = members.insert_one(&next).await {
        if matches!(e.kind.as_ref(),ErrorKind::Write(WriteFailure::WriteError(w)) if w.code==11000)
        {
            return Err(StatusCode::CONFLICT);
        }
        return Err(STORAGE);
    }
    finish_counter(db, &next).await?;
    Ok(next)
}

pub fn watch(stream: &Changes, db: Database) {
    stream.watch(Subscription {
        name: "CommunityMembershipCounters",
        collections: vec!["activityMembers"],
        fields: vec!["groupCounterState"],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let db = db.clone();
            Box::pin(async move { recover(&db).await })
        }),
    });
}

pub async fn recover(db: &Database) -> mongodb::error::Result<Option<Instant>> {
    let members = db.collection::<Document>("activityMembers");
    let filter = doc! {"ownerType":"community","$or":[{"groupCounterState":null},{"groupCounterState.pending":{"$ne":null}}]};
    let mut rows = members.find(filter).limit(50).await?;
    let mut count = 0;
    while let Some(mut row) = rows.try_next().await? {
        count += 1;
        if matches!(row.get("groupCounterState"), None | Some(Bson::Null)) {
            let state = counter_state(&row, None);
            let result = members
                .update_one(
                    previous_identity(&row),
                    doc! {"$set":{"groupCounterState":&state}},
                )
                .await?;
            if result.matched_count == 0 {
                continue;
            }
            row.insert("groupCounterState", state);
        }
        finish_counter(db, &row)
            .await
            .map_err(mongodb::error::Error::custom)?;
    }
    Ok((count == 50).then(|| Instant::now() + Duration::from_secs(10)))
}

// Preserve activity and notification fields updated independently of membership.
pub async fn transition(
    db: &Database,
    next: &mut Document,
    previous: &Document,
) -> Result<(), StatusCode> {
    finish_counter(db, previous).await?;
    next.insert("groupCounterState", counter_state(next, Some(previous)));
    let mut filter = previous_identity(previous);
    filter.insert("groupCounterState.pending", Bson::Null);
    let mut fields = Document::new();
    for key in [
        "status",
        "role",
        "requestKind",
        "pendingSource",
        "organizerOnly",
        "actionAtIso",
        "updatedDate",
        "communityAction",
        "communityActor",
        "managerGrantedByUserId",
        "votingEligible",
        "groupCounterState",
    ] {
        fields.insert(key, next.get(key).cloned().unwrap_or(Bson::Null));
    }
    let result = db
        .collection::<Document>("activityMembers")
        .update_one(filter, doc! {"$set":fields})
        .await
        .map_err(|_| STORAGE)?;
    if result.matched_count == 0 {
        return Err(StatusCode::CONFLICT);
    }
    finish_counter(db, next).await
}
