use super::asset_tickets::{optional, text};
use crate::domain::events::service::event_ticket::{CheckInResult, check_in};
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{first_non_blank, initials},
    domain::{
        accounts::{count, profile_strings},
        notifications::{NotificationDelivery, NotificationIntent},
    },
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use time::OffsetDateTime;

pub async fn validate_ticket(
    db: &Database,
    user: &Document,
    code: &str,
    outbox: &impl NotificationDelivery,
) -> Result<Value> {
    let now = OffsetDateTime::now_utc();
    let result = check_in(db, code, user, now).await?;
    let actor = text(user, "userId");
    let mut response = json!({"valid":result.reason=="valid","reason":result.reason,"ticket":null});
    match result.reason {
        "already_used" => {
            if result.record_replay(db, actor, now).await.is_err() {
                eprintln!("Could not record ticket replay")
            }
        }
        "valid" => response["ticket"] = ticket_payload(db, &result).await,
        _ => return Ok(response),
    }
    if outbox
        .enqueue(&ticket_notification(&result, actor))
        .await
        .is_err()
    {
        eprintln!("Could not queue ticket notification")
    }
    Ok(response)
}

async fn ticket_payload(db: &Database, result: &CheckInResult) -> Value {
    let event = &result.event;
    let ticket = &result.ticket;
    let uid = text(ticket, "holderUserId");
    let profile = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":uid})
        .projection(doc! {"name":1,"initials":1,"images":1,"age":1,"city":1})
        .await;
    let role = if profile.is_ok() && matches!(result.role.as_str(), "Admin" | "Manager") {
        result.role.as_str()
    } else {
        "Member"
    };
    let holder = match profile {
        Ok(value) => value.unwrap_or_default(),
        Err(_) => {
            eprintln!("Could not load ticket holder");
            Document::new()
        }
    };
    let name = text(&holder, "name");
    let avatar = profile_strings(&holder, "images")
        .into_iter()
        .next()
        .unwrap_or_default();
    json!({"code":text(ticket,"code"),"holderUserId":uid,"holderName":first_non_blank([name,uid]),"holderInitials":optional(text(&holder,"initials")).map(str::to_owned).unwrap_or_else(||initials(name)),
 "holderAvatarUrl":avatar,"holderAge":count(&holder,"age").max(0),"holderCity":text(&holder,"city"),"holderRole":role,
 "eventId":text(event,"sourceId"),"eventTitle":text(event,"title"),"eventSubtitle":text(event,"subtitle"),"eventTimeframe":text(event,"timeframe"),
 "eventDateLabel":first_non_blank([text(event,"startAtIso"),text(event,"timeframe")]).unwrap_or_default(),"issuedAtIso":optional(text(ticket,"issuedAtIso")),"usedAtIso":optional(text(ticket,"usedAtIso"))})
}

fn ticket_notification(result: &CheckInResult, actor: &str) -> NotificationIntent {
    let logo = "/assets/logo/heart.webp";
    let id = text(&result.event, "sourceId");
    let tid = result.ticket_id();
    let mut payload = BTreeMap::from([
        ("eventId".into(), id.to_owned()),
        (
            "eventTitle".into(),
            optional(text(&result.event, "title"))
                .unwrap_or("Event")
                .into(),
        ),
        ("eventScope".into(), "tickets".into()),
        ("usedAtIso".into(), text(&result.ticket, "usedAtIso").into()),
        ("ticketStatus".into(), "checked-in".into()),
        (
            "notification_message_key".into(),
            "notification.ticket.checked.in.message".into(),
        ),
    ]);
    let (kind, title, body) = if result.reason == "already_used" {
        payload.extend([
            ("ticketId".to_owned(), tid.clone()),
            ("ticketStatus".into(), "already-used".into()),
            ("actorUserId".into(), actor.into()),
            (
                "notification_message_key".into(),
                "notification.ticket.reuse.message".into(),
            ),
            ("notification_tone".into(), "warning".into()),
            (
                "notification_aggregation_key".into(),
                format!("event-ticket-replay:{tid}"),
            ),
        ]);
        (
            "event-ticket-replay-warning",
            "Ticket reuse warning",
            "This ticket was already used.",
        )
    } else {
        (
            "event-ticket-checked-in",
            "Ticket checked in",
            "Your ticket was checked in.",
        )
    };
    NotificationIntent {
        r#type: kind.into(),
        entity_type: "event".into(),
        entity_id: id.into(),
        recipient_scope: "ticket-holder".into(),
        recipient_user_ids: vec![text(&result.ticket, "holderUserId").into()],
        title: title.into(),
        body: body.into(),
        click_url: "/game".into(),
        icon_url: optional(text(&result.event, "imageUrl"))
            .unwrap_or(logo)
            .into(),
        badge_url: logo.into(),
        tag: format!("{kind}-{tid}"),
        payload,
        created_user: actor.into(),
        ..Default::default()
    }
}
