use mongodb::bson::{Bson, Document};

fn coordinate(d: &Document, key: &str) -> Option<f64> {
    match d.get(key)? {
        Bson::Double(n) if n.is_finite() => Some(*n),
        Bson::Int32(n) => Some(f64::from(*n)),
        Bson::Int64(n) => Some(*n as f64),
        _ => None,
    }
}
pub fn haversine_term(from: &Document, to: &Document) -> Option<f64> {
    let a = from.get_document("locationCoordinates").ok()?;
    let b = to.get_document("locationCoordinates").ok()?;
    let (lat_a, lat_b) = (coordinate(a, "latitude")?, coordinate(b, "latitude")?);
    let lat = ((lat_b - lat_a).to_radians() / 2.).sin();
    let lon = ((coordinate(b, "longitude")? - coordinate(a, "longitude")?).to_radians() / 2.).sin();
    let h =
        (lat * lat + lat_a.to_radians().cos() * lat_b.to_radians().cos() * lon * lon).clamp(0., 1.);
    Some(h)
}
pub fn haversine_meters(from: &Document, to: &Document) -> Option<f64> {
    let h = haversine_term(from, to)?;
    Some(6_371_000. * 2. * h.sqrt().atan2((1. - h).sqrt()))
}
