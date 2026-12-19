use mongodb::{
    Database,
    bson::{Bson, DateTime, Document, doc},
    error::Result,
    options::{UpdateOneModel, WriteModel},
};
use myscoutee_base::domain::chat::pair_id;
pub struct Meeting<'a> {
    pub left: &'a str,
    pub right: &'a str,
    pub event_id: &'a str,
    pub event_name: &'a str,
    pub projected_at_ms: i64,
}
pub async fn project_meetings<'a>(
    db: &Database,
    meetings: impl IntoIterator<Item = Meeting<'a>>,
) -> Result<()> {
    let ns = db.collection::<Document>("userFriendships").namespace();
    let mut writes: Vec<WriteModel> = vec![];
    for m in meetings {
        let date = DateTime::from_millis(m.projected_at_ms);
        let boundary = |field: &str, op: &str| doc! {"$or":[{"$eq":[{"$ifNull":[field,false]},false]},{op:[date,field]}]};
        let earlier = boundary("$friendsSince", "$lt");
        let later = boundary("$lastMetAt", "$gt");
        let mut values = doc! {"leftUserId":{"$literal":m.left},"rightUserId":{"$literal":m.right}};
        let mut set = |key: &str, value: Bson, condition: &Document| {
            values.insert(
                key,
                doc! {"$cond":[condition,{"$literal":value},format!("${key}")]},
            );
        };
        set("friendsSince", date.into(), &earlier);
        set("firstEventId", m.event_id.into(), &earlier);
        set("lastMetAt", date.into(), &later);
        set("lastEventId", m.event_id.into(), &later);
        set("lastEventName", m.event_name.into(), &later);
        writes.push(
            UpdateOneModel::builder()
                .namespace(ns.clone())
                .filter(doc! {"_id":pair_id(m.left,m.right)})
                .update(vec![doc! {"$set":values}])
                .upsert(true)
                .build()
                .into(),
        );
    }
    if !writes.is_empty() {
        db.client().bulk_write(writes).ordered(false).await?;
    }
    Ok(())
}
