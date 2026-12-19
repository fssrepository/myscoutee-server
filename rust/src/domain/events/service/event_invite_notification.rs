use super::activities_members::text;
use mongodb::bson::Document;
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, parse_exact_instant},
    domain::notifications::{NotificationDelivery, NotificationIntent},
};
use std::collections::BTreeMap;
use uuid::Uuid;

pub async fn notify_invitees(
    outbox: &impl NotificationDelivery,
    event: &Document,
    invited: &[String],
    actor: &str,
) -> Result<(), axum::http::StatusCode> {
    let ids = distinct_ids(invited.iter().map(String::as_str).filter(|id| *id != actor));
    if ids.is_empty() || event.is_empty() {
        return Ok(());
    }
    let title = first_non_blank([text(event, "title"), "New event invitation"]).unwrap();
    let location = text(event, "location");
    let id = text(event, "sourceId");
    let (body, key) = if location.is_empty() {
        (
            "Event invitation".to_owned(),
            "notification.kind.event-invite.message",
        )
    } else {
        (
            format!("Invitation · {location}"),
            "notification.kind.event-invite.message.location",
        )
    };
    let mut payload = BTreeMap::from([
        ("eventId".to_owned(), id.to_owned()),
        ("eventTitle".into(), title.into()),
        ("location".into(), location.into()),
        ("startAtIso".into(), text(event, "startAtIso").into()),
        ("eventScope".into(), "invitations".into()),
        ("invitationOccurrenceId".into(), Uuid::new_v4().to_string()),
        ("notification_message_key".into(), key.into()),
        ("senderUserId".into(), actor.into()),
    ]);
    if let Some(t) = ["updatedDate", "createdDate", "startAtIso"]
        .iter()
        .find_map(|k| parse_exact_instant(text(event, k)))
    {
        let millis = t.unix_timestamp_nanos() / 1_000_000;
        if millis > 0 {
            payload.insert("timestampMillis".into(), millis.to_string());
        }
    }
    outbox
        .enqueue(&NotificationIntent {
            r#type: "event-invite".into(),
            entity_type: "event".into(),
            entity_id: id.into(),
            recipient_scope: "invitees".into(),
            recipient_user_ids: ids,
            title: title.into(),
            body,
            click_url: "/game".into(),
            icon_url: text(event, "imageUrl").into(),
            tag: format!("event-invite-{id}"),
            payload,
            created_user: actor.into(),
            ..Default::default()
        })
        .await
        .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(())
}

pub(super) async fn notify_join_request_changed(
    outbox: &impl NotificationDelivery,
    event: &Document,
    user: &Document,
    admins: &[String],
    now: &str,
    cancelled: bool,
) -> Result<(), axum::http::StatusCode> {
    let uid = text(user, "userId");
    let id = text(event, "sourceId");
    let recipients = distinct_ids(admins.iter().map(String::as_str))
        .into_iter()
        .filter(|a| a != uid)
        .collect::<Vec<_>>();
    if recipients.is_empty() {
        return Ok(());
    }
    let title = first_non_blank([text(event, "title"), "New event invitation"]).unwrap();
    let (kind, action, tone, badge, label, stamp, body) = if cancelled {
        (
            "event-admin-join-request-cancelled",
            "cancelled",
            "warning",
            "cancelled",
            "Cancelled",
            "cancelledAtIso",
            "Join request cancelled.",
        )
    } else {
        (
            "event-admin-join-request",
            "requested",
            "accent",
            "pending",
            "Pending",
            "requestedAtIso",
            "Join request received.",
        )
    };
    let payload = BTreeMap::from([
        ("eventId".into(), id.to_owned()),
        ("eventTitle".into(), title.into()),
        ("eventScope".into(), "members".into()),
        ("memberUserId".into(), uid.into()),
        (
            "memberName".into(),
            first_non_blank([text(user, "name"), uid])
                .unwrap_or(uid)
                .into(),
        ),
        ("membershipAction".into(), action.into()),
        ("senderUserId".into(), uid.into()),
        ("notification_tone".into(), tone.into()),
        (
            "notification_message_key".into(),
            format!("notification.event.join.{action}.message"),
        ),
        (
            "notification_status_badge_key".into(),
            format!("notification.event.join.{badge}.badge"),
        ),
        ("notification_status_badge_fallback".into(), label.into()),
        ("notification_status_badge_tone".into(), tone.into()),
        ("joinRequestOccurrenceId".into(), Uuid::new_v4().to_string()),
        (stamp.into(), now.into()),
    ]);
    outbox
        .enqueue(&NotificationIntent {
            r#type: kind.into(),
            entity_type: "event".into(),
            entity_id: id.into(),
            recipient_scope: "event-admins".into(),
            recipient_user_ids: recipients,
            title: title.into(),
            body: body.into(),
            click_url: "/game".into(),
            icon_url: text(event, "imageUrl").into(),
            tag: format!("{kind}-{id}-{uid}"),
            payload,
            created_user: uid.into(),
            ..Default::default()
        })
        .await
        .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(())
}

use super::event_member_actions::EventApproval;

pub async fn notify_approved(
    outbox: &impl NotificationDelivery,
    a: &EventApproval,
    target: &str,
    actor: &str,
) -> Result<(), axum::http::StatusCode> {
    let id = text(&a.event, "sourceId");
    let title = first_non_blank([text(&a.event, "title"), "New event invitation"]).unwrap();
    let kind = "event-member-approved";
    let payload = BTreeMap::from([
        ("eventId".into(), id.to_owned()),
        ("eventTitle".into(), title.to_owned()),
        ("eventScope".into(), "members".into()),
        ("memberUserId".into(), target.to_owned()),
        ("membershipAction".into(), "approved".into()),
        ("notification_tone".into(), "success".into()),
        (
            "notification_status_badge_fallback".into(),
            "Approved".into(),
        ),
        ("notification_status_badge_tone".into(), "success".into()),
        ("approvalOccurrenceId".into(), Uuid::new_v4().to_string()),
        ("senderUserId".into(), actor.to_owned()),
        ("approvedAtIso".into(), a.at.clone()),
    ]);
    outbox
        .enqueue(&NotificationIntent {
            r#type: kind.into(),
            entity_type: "event".into(),
            entity_id: id.into(),
            recipient_scope: "event-member".into(),
            recipient_user_ids: vec![target.into()],
            title: title.into(),
            body: format!("Your request to join {title} was approved."),
            click_url: "/game".into(),
            icon_url: text(&a.event, "imageUrl").into(),
            tag: format!("{kind}-{id}-{target}"),
            created_user: actor.into(),
            payload,
            ..Default::default()
        })
        .await
        .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(())
}

pub async fn notify_joined(
    outbox: &impl NotificationDelivery,
    a: &EventApproval,
    target: &str,
) -> Result<(), axum::http::StatusCode> {
    if a.recipients.is_empty() {
        return Ok(());
    }
    let id = text(&a.event, "sourceId");
    let title = first_non_blank([text(&a.event, "title"), "New event invitation"]).unwrap();
    let (kind, heading, body, tag, action, when, occurrence) = if a.invitation {
        (
            "event-invitation-accepted",
            "Event invitation accepted",
            format!("{} accepted the invitation to {title}.", a.member_name),
            format!("event-invitation-accepted-{id}-{target}"),
            "accepted",
            "acceptedAtIso",
            None,
        )
    } else {
        let occurrence = Uuid::new_v4().to_string();
        (
            "event-member-joined",
            title,
            format!("{} joined {title}.", a.member_name),
            format!("event-member-joined-{id}-{target}-{occurrence}"),
            "joined",
            "joinedAtIso",
            Some(occurrence),
        )
    };
    let mut payload = BTreeMap::from([
        ("eventId".into(), id.to_owned()),
        ("eventTitle".into(), title.to_owned()),
        ("eventScope".into(), "members".into()),
        ("memberUserId".into(), target.to_owned()),
        ("memberName".into(), a.member_name.clone()),
        ("membershipAction".into(), action.into()),
        ("notification_tone".into(), "accent".into()),
        (when.into(), a.at.clone()),
    ]);
    if let Some(value) = occurrence {
        payload.insert("joinOccurrenceId".into(), value);
    }
    outbox
        .enqueue(&NotificationIntent {
            r#type: kind.into(),
            entity_type: "event".into(),
            entity_id: id.into(),
            recipient_scope: "event-participants".into(),
            recipient_user_ids: a.recipients.clone(),
            title: heading.into(),
            body,
            click_url: "/game".into(),
            icon_url: text(&a.event, "imageUrl").into(),
            tag,
            created_user: target.into(),
            payload,
            ..Default::default()
        })
        .await
        .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(())
}

pub async fn notify_event_member_status(
    outbox: &impl NotificationDelivery,
    change: &super::event_member_actions::EventMemberStatus,
    target: &str,
    actor: &str,
) -> Result<(), axum::http::StatusCode> {
    let id = text(&change.event, "sourceId");
    let title = first_non_blank([text(&change.event, "title")]).unwrap_or("New event invitation");
    let kind = format!("event-member-{}", change.action);
    let tone = if change.action == "reinstated" {
        "success"
    } else {
        "warning"
    };
    let (target_role, occurrence_key, stamp_key) = match change.action {
        "removed" => ("removed-member", "removalOccurrenceId", "removedAtIso"),
        "left" => ("affected-member", "leaveOccurrenceId", "leftAtIso"),
        _ => ("affected-member", "membershipOccurrenceId", "changedAtIso"),
    };
    let occurrence = Uuid::new_v4().to_string();
    let audience = distinct_ids(
        change
            .accepted
            .iter()
            .map(String::as_str)
            .filter(|u| *u != actor && *u != target),
    );
    let affected = if actor != target {
        vec![target.to_owned()]
    } else {
        Vec::new()
    };
    for (role, scope, users, body) in [
        (
            target_role,
            target_role,
            affected,
            format!("You were {} {title}.", change.description),
        ),
        (
            "event-participant",
            "event-participants",
            audience,
            if change.action == "left" {
                format!("{} left {title}.", change.name)
            } else {
                format!("{} was {} {title}.", change.name, change.description)
            },
        ),
    ] {
        if users.is_empty() {
            continue;
        }
        let payload = [
            ("eventId", id),
            ("parentEventId", id),
            ("eventTitle", title),
            ("eventScope", "members"),
            ("memberUserId", target),
            ("memberName", &change.name),
            ("membershipAction", change.action),
            ("notification_tone", tone),
            (occurrence_key, &occurrence),
            ("senderUserId", actor),
            (stamp_key, &change.at),
            ("recipientRole", role),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        outbox
            .enqueue(&NotificationIntent {
                r#type: kind.clone(),
                entity_type: "event".into(),
                entity_id: id.into(),
                recipient_scope: scope.into(),
                recipient_user_ids: users,
                title: title.into(),
                body,
                click_url: "/game".into(),
                icon_url: text(&change.event, "imageUrl").into(),
                tag: if role == "event-participant" && matches!(change.action, "removed" | "left") {
                    format!("{kind}-{id}-{target}-{occurrence}")
                } else {
                    format!("{kind}-{id}-{target}")
                },
                created_user: actor.into(),
                payload,
                ..Default::default()
            })
            .await
            .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
    }
    Ok(())
}

impl super::event_cancellation::EventAction {
    pub async fn notify_pending_invitees(
        &self,
        outbox: &impl NotificationDelivery,
        event: &Document,
    ) -> Result<(), axum::http::StatusCode> {
        let ids =
            myscoutee_base::domain::accounts::profile_strings(&self.before, "invitedMemberUserIds")
                .into_iter()
                .filter(|uid| {
                    super::event_join::join_has(&self.before, "pendingMemberUserIds", uid)
                })
                .collect::<Vec<_>>();
        notify_invitees(outbox, event, &ids, &self.actor).await
    }
}

pub async fn notify_tournament_start_review(
    outbox: &impl NotificationDelivery,
    event: &Document,
    snapshot: &Document,
    actor: &str,
) -> Result<(), axum::http::StatusCode> {
    use super::{event_lifecycle_work::first_tournament_stage, event_ownership::stored_status};
    use crate::domain::events::document::activity_event::stage_status;
    let id = text(event, "sourceId");
    if id.is_empty() || stored_status(event) != "A" {
        return Ok(());
    }
    let Some(first) = event
        .get_array("subEvents")
        .ok()
        .and_then(|v| first_tournament_stage(v))
        .filter(|s| stage_status(s) == "RS")
    else {
        return Ok(());
    };
    let admins = myscoutee_base::domain::accounts::profile_strings(snapshot, "admins");
    let recipients = distinct_ids(
        admins
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(text(event, "creatorUserId"))),
    );
    if recipients.is_empty() {
        return Ok(());
    }
    let stage = first_non_blank([text(first, "name"), text(first, "id")]).unwrap_or("Stage");
    let intent = StageNotice {
        event,
        stage,
        action: "start-review",
    }
    .message(
        actor,
        "event-tournament-start-review",
        "event-admins",
        recipients,
        "Tournament needs start review".into(),
        format!("Finalize members and start {stage} when ready."),
        BTreeMap::new(),
    );
    outbox
        .enqueue(&intent)
        .await
        .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(())
}

pub(super) struct StageNotice<'a> {
    pub event: &'a Document,
    pub stage: &'a str,
    pub action: &'a str,
}
impl StageNotice<'_> {
    pub fn message(
        &self,
        actor: &str,
        kind: &str,
        scope: &str,
        recipients: Vec<String>,
        title: String,
        body: String,
        mut payload: BTreeMap<String, String>,
    ) -> NotificationIntent {
        let id = text(self.event, "sourceId");
        let logo = "/assets/logo/heart.webp";
        payload.insert("eventId".into(), id.into());
        payload.insert("eventTitle".into(), text(self.event, "title").into());
        payload.insert("stageTitle".into(), self.stage.into());
        payload.insert("stageAction".into(), self.action.into());
        let mut tag = format!("{kind}-{id}");
        if let Some(rev) = payload.get("stageResultRevision") {
            tag.push_str("-r");
            tag.push_str(rev);
        }
        NotificationIntent {
            r#type: kind.into(),
            entity_type: "event".into(),
            entity_id: id.into(),
            recipient_scope: scope.into(),
            recipient_user_ids: recipients,
            title,
            body,
            click_url: "/game".into(),
            icon_url: first_non_blank([text(self.event, "imageUrl")])
                .unwrap_or(logo)
                .into(),
            badge_url: logo.into(),
            tag,
            payload,
            created_user: actor.into(),
            ..Default::default()
        }
    }
}

impl super::event_sync::EventSync {
    pub async fn notify_ticketing(
        &self,
        outbox: &impl NotificationDelivery,
        snapshot: &Document,
    ) -> Result<(), axum::http::StatusCode> {
        if !self.ticketing_enabled() {
            return Ok(());
        }
        let creator = text(&self.event, "creatorUserId");
        let mut recipients =
            myscoutee_base::domain::accounts::profile_strings(snapshot, "acceptedMemberUserIds");
        recipients.retain(|uid| uid != creator);
        if recipients.is_empty() {
            return Ok(());
        }
        let title = first_non_blank([text(&self.event, "title")]).unwrap_or("Event");
        let badge = "/assets/logo/heart.webp";
        outbox
            .enqueue(&NotificationIntent {
                r#type: "event-ticketing-enabled".into(),
                entity_type: "event".into(),
                entity_id: self.id.clone(),
                recipient_scope: "accepted-participants".into(),
                recipient_user_ids: recipients,
                title: "Your event ticket is ready".into(),
                body: format!(
                    "Ticketing is now enabled for {title}. Open Tickets to view your entry code."
                ),
                click_url: "/game".into(),
                icon_url: first_non_blank([text(&self.event, "imageUrl")])
                    .unwrap_or(badge)
                    .into(),
                badge_url: badge.into(),
                tag: format!("event-ticketing-enabled-{}", self.id),
                payload: [
                    ("eventId".into(), self.id.clone()),
                    ("eventTitle".into(), title.into()),
                    ("eventScope".into(), "tickets".into()),
                    ("ticketing".into(), "enabled".into()),
                ]
                .into_iter()
                .collect(),
                created_user: self.actor.clone(),
                ..Default::default()
            })
            .await
            .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
        Ok(())
    }
}
