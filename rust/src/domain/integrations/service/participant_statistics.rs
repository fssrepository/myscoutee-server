use crate::domain::payments::service::{affiliate::affiliate_summary, payment_euro::number};
use futures_util::{TryStreamExt, future::BoxFuture};
use mongodb::{
    Database,
    bson::{Document, doc},
};
use serde_json::{Value, json};

pub fn account_summaries(
    db: Database,
    owner: String,
) -> BoxFuture<'static, mongodb::error::Result<(Value, Value)>> {
    Box::pin(async move {
        let affiliate = affiliate_summary(&db, &owner).await?;
        // Invitations to several events still represent one external participant.
        let row=db.collection::<Document>("integrationParticipantInvites").aggregate([
   doc!{"$match":{"ownerUserId":owner,"reusable":{"$ne":true}}},
   doc!{"$group":{"_id":"$participantId","registered":{"$max":{"$cond":[{"$ne":[{"$ifNull":["$claimedUserId",""]},""]},1,0]}}}},
   doc!{"$group":{"_id":null,"imported":{"$sum":1},"registered":{"$sum":"$registered"}}}
  ]).await?.try_next().await?.unwrap_or_default();
        Ok((
            affiliate,
            json!({"registered":number(&row,"registered"),"imported":number(&row,"imported")}),
        ))
    })
}
