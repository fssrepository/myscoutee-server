use crate::common::util::distance_util::haversine_term;
use mongodb::bson::Document;

pub fn distance(owner: &Document, viewer: &Document) -> Option<f64> {
    Some((12742. * haversine_term(owner, viewer)?.sqrt().asin() * 10.).round() / 10.)
}
