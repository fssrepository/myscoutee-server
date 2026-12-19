use mongodb::{Cursor, Database, bson::doc};
use serde::Deserialize;

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Payment {
    pub status: String,
    provider: Option<String>,
    checkout_session_id: Option<String>,
    gateway_session_id: Option<String>,
    pub created_date: Option<String>,
    pub user_id: Option<String>,
    pub source_id: Option<String>,
    pub amount: Option<f64>,
    pub currency: Option<String>,
    pub refunded_amount: Option<f64>,
    pub refund_currency: Option<String>,
}

impl Payment {
    pub fn simulated(&self) -> bool {
        let dummy = |id: &Option<String>| {
            id.as_deref().is_some_and(|s| {
                s.trim()
                    .get(..6)
                    .is_some_and(|v| v.eq_ignore_ascii_case("dummy_"))
            })
        };
        self.provider
            .as_deref()
            .is_some_and(|p| p.trim().eq_ignore_ascii_case("dummy"))
            || dummy(&self.checkout_session_id)
            || dummy(&self.gateway_session_id)
    }
}

pub async fn candidates(db: &Database, daily: bool) -> mongodb::error::Result<Cursor<Payment>> {
    let filter = doc! {"status":{"$in":["approved","partially_refunded","refunded"]},"provider":{"$ne":"dummy"},"auditKind":{"$in":[null,"","payment"]}};
    let mut fields = doc! {"_id":0,"status":1,"provider":1,"checkoutSessionId":1,"gatewaySessionId":1,"createdDate":1,"amount":1,"currency":1,"refundedAmount":1,"refundCurrency":1};
    if !daily {
        fields.insert("sourceId", 1);
        fields.insert("userId", 1);
    }
    db.collection::<Payment>("payments")
        .find(filter)
        .projection(fields)
        .await
}
