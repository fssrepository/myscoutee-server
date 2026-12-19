use mongodb::bson::{Bson, Document, doc};
pub(crate) const ITEMS: &str = "eventCheckoutBasketItems";
pub(crate) const ACTIVE: [&str; 6] = [
    "draft",
    "confirmed",
    "waiting",
    "approval-pending",
    "approved",
    "pay",
];
pub(crate) const RESERVED: [&str; 3] = ["pending", "active", "failed"];
pub(crate) const DISPLAY: [&str; 4] = ["pending", "active", "failed", "succeeded"];

pub(crate) fn basket_filter(source: impl Into<Bson>, states: &[&str]) -> Document {
    doc! {"sourceId":source.into(),"status":{"$in":ACTIVE.to_vec()},"$or":[{"resultState":{"$exists":false}},{"resultState":{"$in":states.to_vec()}}]}
}

pub(crate) fn basket_order() -> Document {
    doc! {"selectedDateKey":1,"createdAtIso":1,"itemId":1}
}
