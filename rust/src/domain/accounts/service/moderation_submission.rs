use super::home_user_profile::text;
use crate::domain::{
    accounts::dto::auth_dtos::{UserFeedbackSubmitRequest, UserReportUserSubmitRequest},
    chat::service::chat_review::report_evidence,
    content::service::{community_report, user_feedback},
    events::service::event_home_reads::{report_event, report_members, report_organizer},
    notifications::service::role_notification::moderation_submitted,
};
use mongodb::bson::{Bson, Document, doc};
use myscoutee_base::{
    common::{bootstrap::Error, first_non_blank, name_uuid},
    domain::{
        accounts::{AccountLogin, auth::Authenticated, profile_strings},
        administration::{AdminTelemetryEvent, service::admin_telemetry},
    },
};
use serde_json::{Value, json};

const DENIED: &str =
    "reports.can.only.be.submitted.for.an.event.organizer.or.a.member.you.shared.an.event.with";

fn actor(a: &Authenticated) -> Option<(&Document, &str)> {
    let u = a.principal.user.as_ref()?;
    let id = text(u, "userId");
    let has = |key: &str| u.get(key).is_some_and(|v| !matches!(v, Bson::Null));
    let usable = text(u, "profileStatus") == "onboarding"
        || !text(u, "name").is_empty()
        || has("age")
        || has("locationCoordinates")
        || !profile_strings(u, "images").is_empty();
    (!id.is_empty() && usable).then_some((u, id))
}

fn denied(message: &str) -> Value {
    json!({"submitted":false,"message":message})
}

async fn submitted(
    login: &AccountLogin,
    a: &Authenticated,
    user: &str,
    id: String,
    report: bool,
) -> Result<Value, Error> {
    moderation_submitted(login.roles(a.demo), report, &id).await?;
    let key = if report {
        "report.submitted"
    } else {
        "feedback.submitted"
    };
    admin_telemetry::record(
        &a.redis,
        a.demo,
        None,
        AdminTelemetryEvent {
            event_key: key.into(),
            domain: "moderation".into(),
            entity_id: id,
            actor_user_id: user.into(),
            ..Default::default()
        },
    )
    .await;
    Ok(json!({"submitted":true,"message":null}))
}

pub async fn feedback(
    login: &AccountLogin,
    a: &Authenticated,
    r: UserFeedbackSubmitRequest,
) -> Result<Value, Error> {
    let Some((_, user)) = actor(a) else {
        return Ok(denied("account.feedback.error"));
    };
    let id = user_feedback::submit(
        &a.db,
        user,
        r.category.trim(),
        r.subject.trim(),
        r.details.trim(),
    )
    .await?;
    submitted(login, a, user, id, false).await
}

pub async fn report(
    login: &AccountLogin,
    a: &Authenticated,
    r: UserReportUserSubmitRequest,
) -> Result<Value, Error> {
    let Some((profile, user)) = actor(a) else {
        return Ok(denied("account.report.error"));
    };
    let (target, event) = (r.target_user_id.trim(), r.event_id.trim());
    if target.is_empty() || event.is_empty() || target == user {
        return Ok(denied(DENIED));
    }
    let record = report_event(&a.db, event).await?;
    let members = report_members(&a.db, event, user, target).await?;
    let shared = members.contains_key(user) && members.contains_key(target);
    let entry = members.get(target).map(String::as_str).unwrap_or_default();
    let requested = r.member_entry_id.trim();
    if (!shared && !report_organizer(&record, target))
        || (!requested.is_empty() && requested != entry)
    {
        return Ok(denied(DENIED));
    }
    let (mut source, mut source_id, mut source_text) = (
        r.source_type.trim(),
        r.source_id.trim(),
        r.source_text.trim(),
    );
    let (mut chat, mut message, asset) = (r.chat_id.trim(), r.message_id.trim(), r.asset_id.trim());
    let evidence;
    if !chat.is_empty() || source.eq_ignore_ascii_case("chat") {
        let Some(row) = report_evidence(&a.db, profile, target, chat, message).await? else {
            return Ok(denied("account.report.chat.visibility"));
        };
        evidence = row;
        chat = evidence.chat_id.trim();
        message = evidence.id.trim();
        source = "chat";
        if source_id.is_empty() {
            source_id = message
        }
        if source_text.is_empty() {
            source_text = evidence.text.trim()
        }
    }
    let (reason, details) = (r.reason.trim(), r.details.trim());
    let identity = [
        user,
        target,
        event,
        reason,
        details,
        &source.to_lowercase(),
        source_id,
        chat,
        message,
        asset,
    ]
    .join("|");
    let key = format!("user-report:{}", name_uuid(&identity));
    let mut draft = doc! {"targetUserId":target,"eventId":event,"handle":r.handle.trim(),"reason":reason,"details":details};
    let title = first_non_blank([text(&record, "title"), r.event_title.trim()]).unwrap_or_default();
    let start = first_non_blank([text(&record, "startAtIso"), r.event_start_at_iso.trim()])
        .unwrap_or_default();
    for (k, v) in [
        ("memberEntryId", entry),
        ("eventTitle", title),
        ("eventStartAtIso", start),
        ("sourceType", source),
        ("sourceId", source_id),
        ("sourceText", source_text),
        ("chatId", chat),
        ("messageId", message),
        ("assetId", asset),
        ("assetType", r.asset_type.trim()),
    ] {
        if !v.is_empty() {
            draft.insert(k, v);
        }
    }
    let Some(id) = community_report::submit(&a.db, user, &key, draft).await? else {
        return Ok(json!({"submitted":true,"message":"account.report.duplicate"}));
    };
    submitted(login, a, user, id, true).await
}
