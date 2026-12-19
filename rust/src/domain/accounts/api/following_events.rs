use mongodb::bson::Document;
use myscoutee_base::common::parse_exact_instant;
use std::collections::HashSet;
use time::OffsetDateTime;

pub fn boundary(
    event: &Document,
    viewer: &str,
    friends: &HashSet<String>,
    now: OffsetDateTime,
) -> Option<OffsetDateTime> {
    let value = |k| event.get_str(k).unwrap_or_default();
    let creator = value("creatorUserId");
    if value("status") != "A"
        || event.get_bool("generated") == Ok(true)
        || value("eventType").eq_ignore_ascii_case("tournament-room")
        || !value("parentEventId").trim().is_empty()
        || value("sourceId").trim().is_empty()
        || viewer == creator
        || value("visibility") == "Invitation only"
        || value("visibility") == "Friends only" && !friends.contains(creator)
    {
        return None;
    }
    let end = value("endAtIso");
    parse_exact_instant(if end.trim().is_empty() {
        value("startAtIso")
    } else {
        end
    })
    .filter(|t| *t > now)
}
