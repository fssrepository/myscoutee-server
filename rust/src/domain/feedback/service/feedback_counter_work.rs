use crate::domain::accounts::repository::feedback_counter::apply_feedback_receipt;
use futures_util::TryStreamExt;
use mongodb::{
    Database, IndexModel,
    bson::{Document, doc},
    error::{Error, Result},
    options::IndexOptions,
};
use myscoutee_base::common::changes::{Changes, Subscription};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;
use uuid::Uuid;

pub(super) const STATES: &str = "feedbackStates";
pub async fn ensure_indexes(db: &Database) -> Result<()> {
    let states = db.collection::<Document>(STATES);
    states
        .update_many(
            doc! {"version":{"$exists":false}},
            doc! {"$set":{"version":0_i64}},
        )
        .await?;
    let index = |keys: Document, name: Option<&str>, unique: bool, sparse: bool| {
        let mut opts = IndexOptions::default();
        opts.name = name.map(str::to_owned);
        opts.unique = unique.then_some(true);
        opts.sparse = sparse.then_some(true);
        IndexModel::builder().keys(keys).options(opts).build()
    };
    states
        .create_indexes([
            index(doc! {"counterChangeId":1}, None, false, true),
            index(
                doc! {"syncKey":1},
                Some("feedback_state_sync_key"),
                true,
                true,
            ),
            index(
                doc! {"viewerUserId":1,"eventId":1},
                Some("feedback_state_user_event"),
                true,
                false,
            ),
            index(
                doc! {"viewerUserId":1,"updatedDate":-1},
                Some("feedback_state_user_updated"),
                false,
                false,
            ),
            index(
                doc! {"eventId":1,"updatedDate":-1},
                Some("feedback_state_event_updated"),
                false,
                false,
            ),
            index(
                doc! {"removed":1,"submittedAtIso":1,"viewerUserId":1,"eventId":1},
                Some("feedback_state_qmau_window"),
                false,
                false,
            ),
        ])
        .await?;
    db.collection::<Document>("feedbackAnswers")
        .create_indexes([
            index(
                doc! {"syncKey":1},
                Some("feedback_answer_sync_key"),
                true,
                true,
            ),
            index(
                doc! {"viewerUserId":1,"eventId":1,"cardId":1},
                Some("feedback_answer_user_event_card"),
                true,
                false,
            ),
            index(
                doc! {"viewerUserId":1,"eventId":1},
                Some("feedback_answer_user_event"),
                false,
                false,
            ),
            index(
                doc! {"viewerUserId":1,"eventId":1,"submittedAtIso":-1},
                Some("feedback_answer_user_event_submitted"),
                false,
                false,
            ),
            index(
                doc! {"eventId":1,"submittedAtIso":-1},
                Some("feedback_answer_event_submitted"),
                false,
                false,
            ),
            index(
                doc! {"targetUserId":1,"submittedAtIso":-1},
                Some("feedback_answer_target_user_submitted"),
                false,
                false,
            ),
        ])
        .await?;
    db.collection::<Document>(super::feedback_evaluation::EVALUATIONS)
        .create_indexes([
            index(
                doc! {"viewerAccountId":1,"status":1,"createdAtIso":-1,"_id":1},
                Some("feedback_evaluation_viewer"),
                false,
                false,
            ),
            index(
                doc! {"providerAccountId":1,"status":1,"createdAtIso":-1,"_id":1},
                Some("feedback_evaluation_provider"),
                false,
                false,
            ),
        ])
        .await?;
    Ok(())
}

pub(super) fn text<'a>(d: &'a Document, key: &str) -> &'a str {
    d.get_str(key).unwrap_or_default().trim()
}

pub(super) fn prepare_change(fields: &mut Document, deltas: Document) {
    if deltas.is_empty() {
        return;
    }
    let id = Uuid::new_v4().simple().to_string();
    fields.insert("counterChangeId", &id);
    fields.insert("counterChange", doc! {"id":id,"deltas":deltas});
}

pub(super) async fn finish_change(db: &Database, state: &Document) -> Result<()> {
    if !state.contains_key("counterChangeId") && !state.contains_key("counterChange") {
        return Ok(());
    }
    let change = state.get_document("counterChange").map_err(Error::custom)?;
    let id = text(change, "id");
    if id != text(state, "counterChangeId") {
        return Err(Error::custom("invalid feedback counter change"));
    }
    apply_feedback_receipt(db, change).await?;
    db.collection::<Document>(STATES)
        .update_one(
            doc! {"counterChangeId":id},
            doc! {"$unset":{"counterChange":"","counterChangeId":""},"$inc":{"version":1_i64}},
        )
        .await?;
    Ok(())
}

pub fn watch(stream: &Changes, db: Database) {
    stream.watch(Subscription {
        name: "FeedbackCounterWork",
        collections: vec![STATES],
        fields: vec!["counterChangeId"],
        before_wakeup: None,
        disconnect: None,
        run: Arc::new(move || {
            let db = db.clone();
            Box::pin(async move { recover(&db).await })
        }),
    });
}

async fn recover(db: &Database) -> Result<Option<Instant>> {
    let states = db.collection::<Document>(STATES);
    let filter = doc! {"counterChangeId":{"$exists":true}};
    let mut rows = states
        .find(filter.clone())
        .limit(20)
        .projection(doc! {"counterChangeId":1,"counterChange":1})
        .await?;
    let mut found = false;
    while let Some(row) = rows.try_next().await? {
        found = true;
        if finish_change(db, &row).await.is_err() {
            eprintln!("Feedback counter command remains pending");
        }
    }
    if found
        && states
            .find_one(filter)
            .projection(doc! {"_id":1})
            .await?
            .is_some()
    {
        return Ok(Some(Instant::now() + Duration::from_secs(10)));
    }
    Ok(None)
}

pub(super) async fn finish_previous(db: &Database, row: &mut Document) -> Result<()> {
    use mongodb::bson::Bson;
    if row.get_document("counterChange").is_err() {
        return Ok(());
    }
    finish_change(db, row).await?;
    let version = match row.get("version") {
        Some(Bson::Int64(v)) => *v,
        Some(Bson::Int32(v)) => i64::from(*v),
        _ => 0,
    };
    row.insert("version", version + 1);
    row.remove("counterChange");
    row.remove("counterChangeId");
    Ok(())
}
