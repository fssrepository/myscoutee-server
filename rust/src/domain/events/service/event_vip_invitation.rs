use super::activities_members::text;
use mongodb::bson::{Bson, Document, doc};

pub(super) fn issue(
    next: &mut Document,
    current: &Document,
    organizer: bool,
    pricing: Option<&Bson>,
    now: &str,
) {
    if text(current, "eventVipOfferedAtIso") == now {
        return;
    }
    next.insert("eventVipInvitation", organizer);
    next.insert("eventVipAcceptedAtIso", Bson::Null);
    next.insert("eventVipOfferedAtIso", organizer.then_some(now));
    next.insert(
        "eventVipOfferedPricing",
        pricing.filter(|_| organizer).cloned().unwrap_or(Bson::Null),
    );
    if !organizer {
        return;
    }
    audit(next, current, "offered", "invitedByUserId", pricing, now);
}
pub(super) fn accept(next: &mut Document, current: &Document, pricing: Option<&Bson>, now: &str) {
    if current.get_bool("eventVipInvitation") == Ok(true)
        && text(current, "eventVipAcceptedAtIso").is_empty()
    {
        next.insert("eventVipAcceptedAtIso", now);
        next.insert("eventVipOfferedAtIso", current.get("eventVipOfferedAtIso"));
        audit(next, current, "accepted", "userId", pricing, now);
    }
}
fn audit(
    next: &mut Document,
    current: &Document,
    action: &str,
    actor: &str,
    pricing: Option<&Bson>,
    now: &str,
) {
    let id = format!(
        "{}:{}:{}",
        text(next, "ownerId"),
        text(next, "userId"),
        text(next, "eventVipOfferedAtIso")
    );
    let mut entries = current
        .get_array("eventVipPriceAudit")
        .cloned()
        .unwrap_or_default();
    if entries
        .iter()
        .filter_map(Bson::as_document)
        .any(|e| text(e, "invitationId") == id && text(e, "action") == action)
    {
        return;
    }
    entries.push(Bson::Document(doc!{"invitationId":id,"action":action,"actorUserId":text(next,actor),"atIso":now,"pricing":pricing}));
    next.insert("eventVipPriceAudit", entries);
}
