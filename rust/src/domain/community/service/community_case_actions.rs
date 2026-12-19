use super::super::dto::case_details::Command;
use super::{
    case_participants::membership,
    community_case_counter_work::{Audience, CASES, save_record, text, version},
    community_case_items::{documents, snapshot},
    community_case_save::Change,
    community_cases::visible,
};
use super::{community_case_board, community_case_offers};
use crate::domain::{
    accounts::repository::community_group_profiles::workspace, groups::api::base_groups::BASE_IDS,
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{
    common::{iso, mongo_id},
    domain::accounts::profile_strings,
};
use std::collections::HashSet;
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const DENIED: StatusCode = StatusCode::FORBIDDEN;
const CONFLICT: StatusCode = StatusCode::CONFLICT;

fn transition(status: &str, action: &str) -> Result<&'static str, StatusCode> {
    match (status, action) {
        ("open", "start") => Ok("in-progress"),
        ("open" | "in-progress", "complete") => Ok("completed"),
        ("open" | "in-progress", "cancel") => Ok("cancelled"),
        (s, "trash") if s != "trash" => Ok("trash"),
        ("completed" | "cancelled" | "trash", "reopen") => Ok("open"),
        _ => Err(CONFLICT),
    }
}
fn add_member(ids: &mut Vec<String>, id: &str) {
    if !ids.iter().any(|m| m == id) {
        ids.push(id.to_owned());
    }
}
async fn check_provider(
    db: &Database,
    provider: &str,
    service: Option<&str>,
) -> Result<(), StatusCode> {
    workspace(db, provider, BASE_IDS[1]).await?;
    if let Some(service) = service {
        let offering = db
            .collection::<Document>("serviceOfferings")
            .find_one(doc! {"_id":mongo_id::value(service)})
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::NOT_FOUND)?;
        if text(&offering, "baseGroupId") != BASE_IDS[1]
            || text(&offering, "status") != "published"
            || text(&offering, "ownerAccountId") != provider
                && !profile_strings(&offering, "staffAccountIds")
                    .iter()
                    .any(|id| id == provider)
        {
            return Err(BAD);
        }
    }
    Ok(())
}

pub async fn apply(db: &Database, actor: &str, id: &str, q: Command) -> Result<Change, StatusCode> {
    let old = visible(db, actor, id).await?;
    let action = q.action.as_str();
    if matches!(action, "save-board-task" | "edit-offer") && q.version != version(&old) {
        return Err(CONFLICT);
    }
    let manager = text(&old, "ownerAccountId") == actor;
    let current = membership(&old, actor).0;
    let mut status = text(&old, "status");
    let mut row = old.clone();
    let mut states = old
        .get_document("memberStates")
        .cloned()
        .unwrap_or_default();
    let mut participants = profile_strings(&old, "participantAccountIds");
    match action {
        "take-over" => {
            if old
                .get("ownerAccountId")
                .is_some_and(|v| !matches!(v, Bson::Null))
                || status == "trash"
                || !matches!(current, Some("invited" | "accepted"))
            {
                return Err(DENIED);
            }
            row.insert("ownerAccountId", actor);
            states.insert(actor, "accepted");
        }
        "join" | "decline" | "leave" => {
            if status == "trash" || matches!(current, None | Some("removed")) {
                return Err(DENIED);
            }
            if action == "decline" && current != Some("invited")
                || action == "leave" && current != Some("accepted")
            {
                return Err(CONFLICT);
            }
            let next = match action {
                "join" => "accepted",
                "decline" => "declined",
                _ => "left",
            };
            if current == Some(next) {
                return Ok(Change {
                    record: old,
                    action: String::new(),
                });
            }
            states.insert(actor, next);
            if action == "leave" && manager {
                row.insert("ownerAccountId", Bson::Null);
            }
            if !participants.iter().any(|id| {
                let state = if id == actor {
                    Some(next)
                } else {
                    membership(&old, id).0
                };
                matches!(state, Some("accepted" | "invited"))
            }) {
                status = "trash";
            }
            if let Ok(support) = row.get_array_mut("support") {
                for s in support.iter_mut().filter_map(Bson::as_document_mut) {
                    if text(s, "accountId") == actor {
                        s.insert(
                            "status",
                            if next == "accepted" {
                                "accepted"
                            } else {
                                "declined"
                            },
                        );
                    }
                }
            }
        }
        "invite-members" | "remove-member" | "invite-chat" => {
            let members = q
                .member_account_ids
                .filter(|m| !m.is_empty() && m.len() <= 100)
                .ok_or(DENIED)?;
            if !manager || status == "trash" {
                return Err(DENIED);
            }
            let mut chat = profile_strings(&old, "chatAccountIds");
            let mut seen = HashSet::new();
            for member in &members {
                if !seen.insert(member) {
                    continue;
                }
                match action {
                    "invite-members" => {
                        workspace(db, member, BASE_IDS[1]).await?;
                        if membership(&old, member).0 != Some("accepted") {
                            states.insert(member, "invited");
                        }
                        add_member(&mut participants, member)
                    }
                    "remove-member" => {
                        if member == actor || !participants.contains(member) {
                            return Err(BAD);
                        }
                        states.insert(member, "removed");
                        participants.retain(|m| m != member);
                    }
                    _ => {
                        if !participants.contains(member) {
                            return Err(DENIED);
                        }
                        add_member(&mut chat, member)
                    }
                }
            }
            row.insert("chatAccountIds", chat);
        }
        "start" | "complete" | "cancel" | "trash" | "reopen" => {
            if !manager {
                return Err(DENIED);
            }
            status = transition(status, action)?;
        }
        "recommend" | "invite-provider" => {
            let provider = q
                .provider_account_id
                .as_deref()
                .filter(|_| status != "trash")
                .ok_or(BAD)?;
            check_provider(db, provider, q.service_id.as_deref()).await?;
            if action == "recommend" {
                if !manager && current != Some("accepted") {
                    return Err(DENIED);
                }
                let mut recs = documents(&old, "recommendations")
                    .filter(|r| {
                        text(r, "accountId") != actor || text(r, "providerAccountId") != provider
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                recs.push(
                    doc! {"accountId":actor,"providerAccountId":provider,"serviceId":q.service_id},
                );
                row.insert("recommendations", recs);
            } else {
                if !manager {
                    return Err(DENIED);
                }
                let support = documents(&old, "support").collect::<Vec<_>>();
                if support.iter().any(|s| {
                    text(s, "accountId") == provider
                        && s.get_str("serviceId").ok() == q.service_id.as_deref()
                        && text(s, "status") != "declined"
                }) {
                    return Ok(Change {
                        record: old,
                        action: String::new(),
                    });
                }
                let mut support = support
                    .into_iter()
                    .filter(|s| text(s, "accountId") != provider)
                    .cloned()
                    .collect::<Vec<_>>();
                let next = if membership(&old, provider).0 == Some("accepted") {
                    "accepted"
                } else {
                    "invited"
                };
                support.push(doc! {"accountId":provider,"serviceId":q.service_id,"status":next});
                row.insert("support", support);
                add_member(&mut participants, provider);
                states.insert(provider, next);
            }
        }
        "accept-invite" | "decline-invite" => {
            let mut support = documents(&old, "support").cloned().collect::<Vec<_>>();
            let index = support
                .iter()
                .position(|s| text(s, "accountId") == actor && text(s, "status") == "invited")
                .ok_or(DENIED)?;
            let mut own = support.remove(index);
            let next = if action == "accept-invite" {
                "accepted"
            } else {
                "declined"
            };
            own.insert("status", next);
            support.push(own);
            row.insert("support", support);
            states.insert(actor, next);
        }
        "offer" | "edit-offer" | "accept-offer" | "reject-offer" | "pending-offer" => {
            community_case_offers::apply(&mut row, actor, &q)?
        }
        "save-board-task" | "delete-board-task" => {
            community_case_board::apply(&mut row, actor, &q)?
        }
        _ => return Err(BAD),
    }
    let attention = participants
        .iter()
        .filter(|id| {
            let state = states
                .get_str(id.as_str())
                .ok()
                .or_else(|| membership(&old, id).0);
            *id != actor && !matches!(state, Some("removed" | "left" | "declined"))
        })
        .cloned()
        .collect::<Vec<_>>();
    row.insert("status", status);
    row.insert("memberStates", states);
    row.insert("attentionAccountIds", attention);
    row.insert("participantAccountIds", participants);
    row.insert("updatedAtIso", iso(OffsetDateTime::now_utc()));
    let group = text(&old, "communityId");
    let audience = match old.get_document("counterState") {
        Ok(s) => Audience {
            id: group.to_owned(),
            admins: profile_strings(s, "admins"),
            ..Default::default()
        },
        Err(_) => Audience::load(db, group).await.map_err(|_| STORAGE)?,
    };
    let record = save_record(db, CASES, row, Some(&old), &audience).await?;
    let action = match action {
        "leave" if manager => "owner-left",
        "join" | "decline" | "leave" | "invite-members" | "remove-member" | "invite-chat"
        | "save-board-task" | "delete-board-task" | "edit-offer" | "pending-offer" => "updated",
        v => v,
    };
    Ok(Change {
        record,
        action: action.to_owned(),
    })
}
impl Change {
    pub fn snapshot(&self) -> (String, String) {
        let key = format!(
            "{}:{}",
            self.id(),
            version(&self.record).unwrap_or_default()
        );
        (key, snapshot(&self.record))
    }
}
