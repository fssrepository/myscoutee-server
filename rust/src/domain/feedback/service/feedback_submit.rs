use super::{
    feedback::{feedback_event, prepare_transition, state_for_write},
    feedback_counter_work::text,
    feedback_detail::{cards_by_event, mingle},
    feedback_eligibility::{feedback_bucket, save_state},
};
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    affinity::service::affinity_recompute_task::user_changed,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::{first_non_blank, iso},
    domain::notifications::{NotificationDelivery, NotificationIntent},
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use time::OffsetDateTime;
use uuid::Uuid;

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const BAD: StatusCode = StatusCode::BAD_REQUEST;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Submission {
    user_id: Option<String>,
    pub feedback: SubmittedDetail,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmittedDetail {
    pub event_id: String,
    submitted_at_iso: Option<String>,
    cards: Option<Vec<SubmittedCard>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubmittedCard {
    id: Option<String>,
    kind: Option<String>,
    target_user_id: Option<String>,
    target_role: Option<String>,
    answer_primary: Option<String>,
    answer_secondary: Option<String>,
    event_comment: Option<String>,
    selected_trait_ids: Option<Vec<Option<String>>>,
}

fn trimmed(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or_default().trim()
}

pub async fn submit(
    db: &Database,
    profile: &Document,
    req: &Submission,
    outbox: &impl NotificationDelivery,
) -> Result<(), StatusCode> {
    let user = text(profile, "userId");
    let id = req.feedback.event_id.trim();
    if user.is_empty() || id.is_empty() {
        return Err(BAD);
    }
    let requested = trimmed(&req.user_id);
    if !requested.is_empty() && requested != user {
        return Err(StatusCode::FORBIDDEN);
    }
    if !event_member_allowed(db, "feedback.submit", id, profile)
        .await
        .map_err(|_| STORAGE)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let now = OffsetDateTime::now_utc();
    let event = feedback_event(db, user, id, now)
        .await
        .map_err(|_| STORAGE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let allowed = cards_by_event(db, profile, std::slice::from_ref(&event))
        .await
        .map_err(|_| STORAGE)?
        .remove(id)
        .unwrap_or_default();
    let mut by_id = HashMap::new();
    let mut targets = HashSet::new();
    for card in &allowed {
        by_id.insert(card["id"].as_str().unwrap_or_default(), card);
        targets.insert(card["targetUserId"].as_str().unwrap_or_default());
    }
    let stamp = match trimmed(&req.feedback.submitted_at_iso) {
        "" => iso(now),
        s => s.to_owned(),
    };
    let mut answers = vec![];
    let mut changed = vec![];
    let mut seen = HashSet::new();
    for card in req.feedback.cards.iter().flatten() {
        let key = trimmed(&card.id);
        let target = trimmed(&card.target_user_id);
        if mingle(&event) {
            let valid = by_id.get(key).ok_or(BAD)?;
            if valid["kind"].as_str() != card.kind.as_deref() || valid["targetUserId"] != target {
                return Err(BAD);
            }
        }
        if key.is_empty() {
            continue;
        }
        let kind = trimmed(&card.kind);
        let comment = if kind == "event" {
            trimmed(&card.event_comment)
        } else {
            ""
        };
        if comment.chars().count() > 160 {
            return Err(BAD);
        }
        let traits = card
            .selected_trait_ids
            .iter()
            .flatten()
            .map(trimmed)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let fields = doc! {"kind":kind,"targetUserId":(!target.is_empty()).then_some(target),"targetRole":trimmed(&card.target_role),"primaryValue":trimmed(&card.answer_primary),"secondaryValue":trimmed(&card.answer_secondary),"eventComment":comment,"personalityTraitIds":traits,"tags":[],"submittedAtIso":&stamp,"updatedDate":&stamp,"updatedUser":user};
        answers.push((key, fields));
        if !target.is_empty() && seen.insert(target) {
            changed.push(target);
        }
    }
    if answers.is_empty() {
        return Err(BAD);
    }
    let (state, mut fields) = state_for_write(db, user, id, &stamp)
        .await
        .map_err(|_| STORAGE)?;
    let empty = Document::new();
    let previous = state.as_ref().unwrap_or(&empty);
    fields.extend(doc! {"removed":false,"submittedAtIso":&stamp,"removedAtIso":null});
    prepare_transition(&mut fields, previous, &event, user, true, false);
    let collection = db.collection::<Document>("feedbackAnswers");
    for (key, answer) in answers {
        let filter = doc! {"viewerUserId":user,"eventId":id,"cardId":key};
        let insert =
            doc! {"syncKey":Uuid::new_v4().to_string(),"createdUser":user,"createdDate":&stamp};
        collection
            .update_one(filter, doc! {"$set":answer,"$setOnInsert":insert})
            .upsert(true)
            .await
            .map_err(|_| STORAGE)?;
    }
    save_state(db, state.as_ref(), &fields)
        .await
        .map_err(|_| STORAGE)?;
    let recipients: Vec<String> = changed
        .iter()
        .copied()
        .filter(|uid| *uid != user && targets.contains(uid))
        .map(str::to_owned)
        .collect();
    if feedback_bucket(previous) != "feedbacked" && !recipients.is_empty() {
        let title = first_non_blank([text(&event, "title"), "Event"]).unwrap();
        let icon = "/assets/logo/heart.webp";
        let payload = BTreeMap::from([
            ("eventId".into(), id.to_owned()),
            ("eventTitle".into(), title.to_owned()),
            ("senderUserId".into(), user.to_owned()),
        ]);
        outbox
            .enqueue(&NotificationIntent {
                r#type: "feedback-submitted".into(),
                entity_type: "event".into(),
                entity_id: id.into(),
                recipient_scope: "feedback-targets".into(),
                recipient_user_ids: recipients,
                title: "New feedback".into(),
                body: format!("You received feedback for {title}."),
                click_url: "/game".into(),
                icon_url: first_non_blank([text(&event, "imageUrl"), icon])
                    .unwrap()
                    .into(),
                badge_url: icon.into(),
                tag: format!("feedback-submitted-{id}-{user}"),
                payload,
                created_user: user.into(),
                ..Default::default()
            })
            .await
            .map_err(|_| STORAGE)?;
    }
    if !changed.is_empty() {
        let mut rows = db
            .collection::<Document>("users")
            .find(doc! {"userId":{"$in":&changed}})
            .projection(doc! {"userId":1,"workspaceGroupId":1,"profileStatus":1})
            .await
            .map_err(|_| STORAGE)?;
        let mut users = HashMap::new();
        while let Some(row) = rows.try_next().await.map_err(|_| STORAGE)? {
            users.insert(text(&row, "userId").to_owned(), row);
        }
        for uid in changed {
            let user = users.remove(uid).unwrap_or_else(|| doc! {"userId":uid});
            user_changed(db, &user).await.map_err(|_| STORAGE)?;
        }
    }
    Ok(())
}
