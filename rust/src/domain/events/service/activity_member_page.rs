use super::{
    activities_members::{
        event_managers, member_access, member_id, priority, resource, role_of, status, text,
    },
    scoped_asset_members::scoped,
};
use crate::domain::events::dto::activity_members_dtos::MembersRequest;
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, initials, iso, parse_exact_instant, sortable_date},
    domain::accounts::profile_strings,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::{OffsetDateTime, UtcOffset};

pub(super) fn member_request(m: &Document) -> (Option<&str>, Option<&str>, &'static str) {
    match status(m) {
        "accepted" => (None, None, "Recently Active"),
        "disqualified" => (None, None, "Disqualified from this event."),
        "pending" => {
            let source = if text(m, "pendingSource") == "member" {
                "member"
            } else {
                "admin"
            };
            let kind = match text(m, "requestKind") {
                k @ ("payment" | "join" | "invite" | "approval" | "waitlist"
                | "waitlist-invite") => k,
                _ if source == "member" => "join",
                _ => "invite",
            };
            let label = match kind {
                "payment" => "Waiting for payment.",
                "waitlist" => "Waiting for a spot.",
                "waitlist-invite" => "Invitation pending.",
                k if matches!(k, "approval" | "join") || source == "member" => {
                    if text(m, "ownerType") == "asset" {
                        "Waiting for owner approval."
                    } else {
                        "Waiting for admin approval."
                    }
                }
                _ => "Invitation pending.",
            };
            (Some(source), Some(kind), label)
        }
        _ => (None, None, "Invitation pending."),
    }
}

async fn involved(
    db: &Database,
    kind: &str,
    id: &str,
    ids: &[String],
    current: &[Document],
    source: &Document,
    managers: &HashSet<String>,
    now: &str,
) -> mongodb::error::Result<HashMap<String, Vec<Value>>> {
    let mut branches = vec![doc! {"ownerType":kind,"ownerId":id}];
    if kind != "asset" {
        let mut prefix = String::from("^");
        for c in id.chars() {
            if r"\.+*?()|[]{}^$".contains(c) {
                prefix.push('\\')
            }
            prefix.push(c)
        }
        branches.push(doc! {"ownerId":{"$regex":format!("{prefix}:")}});
    }
    let mut rows:Vec<Document>=db.collection::<Document>("activityMembers").find(doc!{"userId":{"$in":ids},"status":{"$nin":["deleted","suppressed","removed"]},"$or":branches}).projection(doc!{"userId":1,"ownerId":1,"ownerType":1,"metWhere":1,"role":1,"status":1,"actionAtIso":1}).await?.try_collect().await?;
    rows.extend_from_slice(current);
    let key = |m: &Document| format!("{}:{}", text(m, "ownerType"), text(m, "ownerId"));
    rows.sort_by_cached_key(|m| (sortable_date(text(m, "actionAtIso")), key(m)));
    let mut seen = HashSet::new();
    let mut history = HashMap::<String, Vec<Value>>::new();
    for m in &rows {
        let (uid, k, owner) = (text(m, "userId"), text(m, "ownerType"), text(m, "ownerId"));
        let title = match k {
            "event" => "Event",
            "subEvent" => "Sub event",
            "group" => "Group",
            "asset" => "Asset",
            _ => continue,
        };
        let entry_id = key(m);
        if owner.is_empty() || !seen.insert((uid, entry_id.clone())) {
            continue;
        }
        let mut label = first_non_blank([text(m, "metWhere"), title])
            .unwrap_or(title)
            .to_owned();
        if let Some((_, tail)) = owner.split_once(":slot:")
            && let Some(date) =
                parse_exact_instant(tail.split_once(':').map_or(tail, |(_, date)| date))
        {
            let d = date.to_offset(UtcOffset::UTC);
            label.push_str(&format!(" · {} {}", &d.month().to_string()[..3], d.day()));
        }
        let state = status(m);
        let role = role_of(m, source, managers);
        let detail = format!(
            "{title} · {}{} · {role}",
            state[..1].to_uppercase(),
            &state[1..]
        );
        history.entry(uid.to_owned()).or_default().push(json!({"id":entry_id,"ownerType":k,"ownerId":owner,"label":label,"detail":detail,"status":state,"role":role,"actionAtIso":first_non_blank([text(m,"actionAtIso"),now])}));
    }
    Ok(history)
}

pub async fn roster(
    db: &Database,
    user: &Document,
    q: &MembersRequest,
    pending: bool,
    sync: bool,
    card: fn(&Document) -> Value,
) -> Result<Vec<Value>, StatusCode> {
    let (kind, id) = (q.owner.kind.trim(), q.owner.id.trim());
    let clean = |v: &Option<String>| v.as_deref().unwrap_or_default().trim().to_owned();
    let (event, stage, request) = (
        clean(&q.event_id),
        clean(&q.sub_event_id),
        clean(&q.asset_request_id),
    );
    let unavailable = |_: mongodb::error::Error| StatusCode::SERVICE_UNAVAILABLE;
    if (!sync && kind.eq_ignore_ascii_case("event") || sync && kind == "event" && !id.is_empty())
        && !member_access(db, user, id, &event, &stage, sync)
            .await
            .map_err(unavailable)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if id.is_empty() || !matches!(kind, "event" | "subEvent" | "group" | "asset") {
        return Ok(vec![]);
    }
    let is_scoped = kind == "asset" && !event.is_empty() && !stage.is_empty();
    if !request.is_empty() && !is_scoped {
        return Ok(vec![]);
    }
    let mut filter = doc! {"ownerType":kind,"ownerId":id};
    if pending && !is_scoped {
        filter.insert("status", "pending");
    }
    let mut rows: Vec<Document> = db
        .collection::<Document>("activityMembers")
        .find(filter)
        .await
        .map_err(unavailable)?
        .try_collect()
        .await
        .map_err(unavailable)?;
    if is_scoped {
        rows = scoped(db, id, &event, &stage, &request, pending, rows)
            .await
            .map_err(unavailable)?;
    }
    rows.retain(|m| {
        !text(m, "userId").is_empty() && !matches!(status(m), "deleted" | "removed" | "suppressed")
    });
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let source = resource(db, kind, id).await.map_err(unavailable)?;
    let managers = event_managers(db, kind, id, &rows)
        .await
        .map_err(unavailable)?;
    let order = |m: &Document| match status(m) {
        "disqualified" => 3,
        "I" => 4,
        _ => priority(m, &source, &managers),
    };
    rows.sort_by(|a, b| {
        order(a)
            .cmp(&order(b))
            .then_with(|| text(b, "actionAtIso").cmp(text(a, "actionAtIso")))
            .then_with(|| text(a, "userId").cmp(text(b, "userId")))
    });
    let ids = distinct_ids(rows.iter().map(|m| text(m, "userId")));
    let now = iso(OffsetDateTime::now_utc());
    let history = involved(db, kind, id, &ids, &rows, &source, &managers, &now)
        .await
        .map_err(unavailable)?;
    let mut users = db
        .collection::<Document>("users")
        .find(doc! {"userId":{"$in":ids}})
        .await
        .map_err(unavailable)?;
    let mut profiles = HashMap::new();
    while let Some(u) = users.try_next().await.map_err(unavailable)? {
        profiles.insert(text(&u, "userId").to_owned(), (card(&u), u));
    }
    let viewer = text(user, "userId");
    let empty = Document::new();
    let mut result = Vec::new();
    for m in &rows {
        let uid = text(m, "userId");
        let profile = profiles.get(uid);
        let u = profile.map_or(&empty, |(_, u)| u);
        let (name, short) = if profile.is_some() {
            (text(u, "name"), text(u, "initials").to_owned())
        } else {
            (uid, initials(uid))
        };
        let gender = if text(u, "gender") == "woman" {
            "woman"
        } else {
            "man"
        };
        let avatar = profile_strings(u, "images")
            .into_iter()
            .next()
            .unwrap_or_default();
        let role = role_of(m, &source, &managers);
        let (pending_source, request_kind, label) = member_request(m);
        let invited = text(m, "invitedByUserId");
        let action = first_non_blank([text(m, "actionAtIso"), &now]).unwrap_or(&now);
        let mid = member_id(m);
        let mut entry = json!({"id":first_non_blank([text(m,"syncKey"),&mid]),"userId":uid,"name":name,"initials":short,"gender":gender,"city":text(u,"city"),"statusText":label,"role":role,"status":status(m),"pendingSource":pending_source,"requestKind":request_kind,"invitedByUserId":invited,"invitedByActiveUser":!viewer.is_empty()&&viewer==invited,"metAtIso":first_non_blank([text(m,"metAtIso"),action]),"actionAtIso":action,"metWhere":text(m,"metWhere"),"avatarUrl":avatar,"profile":profile.map(|(card,_)|card),"involvements":history.get(uid),"revision":first_non_blank([text(m,"updatedDate"),text(m,"actionAtIso"),&mid]),"organizerOnly":m.get_bool("organizerOnly").unwrap_or(false),"votingEligible":false});
        for k in [
            "attendanceStatus",
            "checkedInAtIso",
            "checkedInByUserId",
            "checkedInTicketId",
            "managerGrantedByUserId",
        ] {
            let value = text(m, k);
            entry[k] = json!(
                (!value.is_empty() && (k != "managerGrantedByUserId" || role == "Manager"))
                    .then_some(value)
            );
        }
        result.push(entry);
    }
    Ok(result)
}
