use super::activities_members::{member_id, text};
use crate::domain::access::security::member_policy_facts::can_manage_event;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
    options::ReturnDocument,
};
use myscoutee_base::{
    common::{iso, parse_instant, sortable_date},
    domain::accounts::profile_strings,
};
use time::OffsetDateTime;
use uuid::Uuid;

fn normalize_ticket(code: &str) -> Option<String> {
    let code = code.trim();
    if code.len() != 40 || !code.get(..4)?.eq_ignore_ascii_case("TKT-") {
        return None;
    }
    let raw = &code[4..];
    let id = Uuid::parse_str(raw).ok()?;
    if id.get_version_num() != 4
        || !matches!(raw.as_bytes()[19], b'8' | b'9' | b'a' | b'A' | b'b' | b'B')
        || !raw.eq_ignore_ascii_case(&id.to_string())
    {
        return None;
    }
    Some(format!("TKT-{id}"))
}

#[derive(Default)]
pub struct CheckInResult {
    pub reason: &'static str,
    pub ticket: Document,
    pub event: Document,
    pub role: String,
}

impl CheckInResult {
    pub fn ticket_id(&self) -> String {
        member_id(&self.ticket)
    }
    fn invalid(reason: &'static str) -> Self {
        Self {
            reason,
            ..Self::default()
        }
    }
}

pub(super) fn ticket_admin(event: &Document, uid: &str) -> bool {
    !uid.is_empty()
        && (text(event, "creatorUserId") == uid
            || profile_strings(event, "admins").iter().any(|a| a == uid))
}

pub(super) fn ticket_active(event: &Document) -> bool {
    event.get_str("status") == Ok("A") && text(event, "cancelledAtIso").is_empty()
}

async fn ticket_canonical(db: &Database, id: &str) -> Result<Option<Document>> {
    let mut rows=db.collection::<Document>("events").find(doc!{"sourceId":id,"$expr":{"$eq":["$ownerUserId","$creatorUserId"]}}).projection(doc!{"sourceId":1,"updatedDate":1,"creatorUserId":1,"admins":1,"title":1,"subtitle":1,"timeframe":1,"startAtIso":1,"endAtIso":1,"status":1,"ticketing":1,"expired":1,"cancelledAtIso":1,"imageUrl":1}).await?;
    let mut best: Option<Document> = None;
    while let Some(row) = rows.try_next().await? {
        if best.as_ref().is_none_or(|old| {
            sortable_date(text(&row, "updatedDate")) > sortable_date(text(old, "updatedDate"))
        }) {
            best = Some(row);
        }
    }
    Ok(best)
}

async fn project_attendance(db: &Database, ticket: &Document) -> Result<()> {
    let used = text(ticket, "usedAtIso");
    let scanner = text(ticket, "usedByUserId");
    let key = member_id(ticket);
    if parse_instant(used).is_none() || scanner.is_empty() || key.is_empty() {
        return Ok(());
    }
    let filter = doc! {"ownerType":"event","ownerId":ticket.get("eventId"),"userId":ticket.get("holderUserId"),"status":"accepted","checkedInAtIso":{"$in":[null,""]}};
    let update = doc! {"attendanceStatus":"checked-in","checkedInAtIso":used,"checkedInByUserId":scanner,"checkedInTicketId":key,"updatedDate":used,"updatedUser":scanner};
    db.collection::<Document>("activityMembers")
        .update_one(filter, doc! {"$set":update})
        .await?;
    Ok(())
}

pub async fn check_in(
    db: &Database,
    code: &str,
    user: &Document,
    now: OffsetDateTime,
) -> Result<CheckInResult> {
    let invalid = |reason| Ok(CheckInResult::invalid(reason));
    let actor = text(user, "userId");
    if actor.is_empty() {
        return invalid("not_authorized");
    }
    let Some(code) = normalize_ticket(code) else {
        return invalid("invalid_code");
    };
    let tickets = db.collection::<Document>("eventTickets");
    let Some(ticket) = tickets.find_one(doc! {"code":&code}).await? else {
        return invalid("not_found");
    };
    let id = text(&ticket, "eventId");
    let holder = text(&ticket, "holderUserId");
    if id.is_empty() || holder.is_empty() {
        return invalid("not_found");
    }
    let state = text(&ticket, "status");
    if state == "D" {
        return invalid("revoked");
    }
    if state != "A" && !state.eq_ignore_ascii_case("active") {
        return invalid("not_found");
    }
    let Some(event) = ticket_canonical(db, id).await? else {
        return invalid("event_unavailable");
    };
    if !can_manage_event(db, id, user).await? {
        return invalid("not_authorized");
    }
    if !ticket_active(&event) {
        return invalid("event_unavailable");
    }
    if event.get_bool("ticketing") != Ok(true) || ticket_admin(&event, holder) {
        return invalid("revoked");
    }
    let Some(member) = db
        .collection::<Document>("activityMembers")
        .find_one(doc! {"ownerType":"event","ownerId":id,"userId":holder,"status":"accepted"})
        .projection(doc! {"role":1})
        .await?
    else {
        return invalid("revoked");
    };
    let role = text(&member, "role").to_owned();
    if !text(&ticket, "usedAtIso").is_empty() {
        project_attendance(db, &ticket).await?;
        return Ok(CheckInResult {
            ticket,
            event,
            role,
            reason: "already_used",
        });
    }
    let end = parse_instant(text(&event, "endAtIso"));
    if event.get_bool("expired") == Ok(true) || end.is_some_and(|t| t <= now) {
        return invalid("expired");
    }
    if end.is_none() {
        return invalid("event_unavailable");
    }
    // Only the first scan can acquire an unused credential, even across API replicas.
    let filter =
        doc! {"_id":ticket.get("_id"),"code":code,"status":"A","usedAtIso":{"$in":[null,""]}};
    let update = doc! {"$set":{"usedAtIso":iso(now),"usedByUserId":actor}};
    let (reason, current) = match tickets
        .find_one_and_update(filter, update)
        .return_document(ReturnDocument::After)
        .await?
    {
        Some(current) => ("valid", current),
        None => match tickets.find_one(doc! {"_id":ticket.get("_id")}).await? {
            Some(current) if !text(&current, "usedAtIso").is_empty() => ("already_used", current),
            _ => return invalid("revoked"),
        },
    };
    project_attendance(db, &current).await?;
    Ok(CheckInResult {
        ticket: current,
        event,
        role,
        reason,
    })
}

pub async fn ensure_indexes(db: &Database) -> Result<()> {
    use mongodb::{IndexModel, options::IndexOptions};
    db.collection::<Document>("eventTickets")
        .create_indexes([
            IndexModel::builder()
                .keys(doc! {"code":1})
                .options(
                    IndexOptions::builder()
                        .name("event_ticket_code".to_owned())
                        .unique(true)
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"eventId":1,"holderUserId":1})
                .options(
                    IndexOptions::builder()
                        .name("event_ticket_active_event_holder".to_owned())
                        .unique(true)
                        .partial_filter_expression(doc! {"status":"A"})
                        .build(),
                )
                .build(),
            IndexModel::builder()
                .keys(doc! {"eventId":1,"usedAtIso":1})
                .options(
                    IndexOptions::builder()
                        .name("event_ticket_event_used".to_owned())
                        .build(),
                )
                .build(),
        ])
        .await?;
    Ok(())
}

// Keep historical codes, including their first scan. Re-admission gets a new credential.
pub(super) async fn synchronize_tickets(
    db: &Database,
    event: &Document,
    eligible: &std::collections::HashSet<String>,
    now: &str,
) -> Result<()> {
    use mongodb::error::{ErrorKind, WriteFailure};
    let id = text(event, "sourceId");
    let tickets = db.collection::<Document>("eventTickets");
    let mut rows = tickets
        .find(doc! {"eventId":id})
        .projection(doc! {"status":1,"holderUserId":1})
        .await?;
    let enabled = event.get_bool("ticketing") == Ok(true) && ticket_active(event);
    let mut active = std::collections::HashSet::new();
    let mut revoke = Vec::new();
    while let Some(row) = rows.try_next().await? {
        let state = text(&row, "status");
        if state != "A" && !state.eq_ignore_ascii_case("active") {
            continue;
        }
        let uid = text(&row, "holderUserId");
        if !enabled || !eligible.contains(uid) || ticket_admin(event, uid) {
            if let Some(key) = row.get("_id") {
                revoke.push(key.clone())
            }
        } else if state == "A" {
            active.insert(uid.to_owned());
        }
    }
    if !revoke.is_empty() {
        tickets
            .update_many(doc! {"_id":{"$in":revoke}}, doc! {"$set":{"status":"D"}})
            .await?;
    }
    if !enabled {
        return Ok(());
    }
    for uid in eligible {
        if active.contains(uid) || ticket_admin(event, uid) {
            continue;
        }
        // A membership may change while the ticket list is being reconciled.
        let Some(current) = ticket_canonical(db, id).await? else {
            continue;
        };
        if !ticket_active(&current)
            || current.get_bool("ticketing") != Ok(true)
            || ticket_admin(&current, uid)
        {
            continue;
        }
        if db
            .collection::<Document>("activityMembers")
            .find_one(doc! {"ownerType":"event","ownerId":id,"userId":uid,"status":"accepted"})
            .projection(doc! {"_id":1})
            .await?
            .is_none()
        {
            continue;
        }
        for _ in 0..5 {
            match tickets.insert_one(doc!{"code":format!("TKT-{}",Uuid::new_v4()),"eventId":id,"holderUserId":uid,"status":"A","issuedAtIso":now}).await{
    Ok(_)=>break,
    Err(e) if matches!(e.kind.as_ref(),ErrorKind::Write(WriteFailure::WriteError(error)) if error.code==11000)=>{
     if tickets.find_one(doc!{"eventId":id,"holderUserId":uid,"status":"A"}).await?.is_some(){break}
    },
    Err(e)=>return Err(e)
   }
        }
    }
    Ok(())
}
