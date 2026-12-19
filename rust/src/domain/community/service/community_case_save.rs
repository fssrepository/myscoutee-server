use super::{
    case_participants::membership,
    community_access::document_id,
    community_case_counter_work::{Audience, CASES, save_record, text, version},
    community_cases::{TYPES, visible},
};
use crate::domain::groups::api::base_groups::BASE_IDS;
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::iso,
    domain::{
        accounts::profile_strings,
        notifications::{NotificationDelivery, NotificationIntent},
    },
};
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use time::OffsetDateTime;
use uuid::Uuid;

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const GROUP: &str = BASE_IDS[1];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveCase {
    pub(super) id: Option<String>,
    pub(super) community_id: Option<String>,
    pub(super) title: String,
    pub(super) description: String,
    pub(super) case_type: String,
    #[serde(default)]
    pub(super) audience_all: bool,
    pub(super) audience_account_ids: Option<Vec<String>>,
    pub(super) version: Option<i64>,
}

pub struct Change {
    pub record: Document,
    pub action: String,
}
pub(super) fn valid_fields(title: &str, description: &str, kind: &str) -> bool {
    !title.trim().is_empty()
        && title.trim().encode_utf16().count() <= 120
        && description.encode_utf16().count() <= 120
        && TYPES.contains(&kind)
}
pub async fn save(db: &Database, actor: &str, q: SaveCase) -> Result<Change, StatusCode> {
    if !valid_fields(&q.title, &q.description, &q.case_type) {
        return Err(BAD);
    }
    let mut group = q.community_id.as_deref().unwrap_or_default().trim();
    let old = if let Some(id) = &q.id {
        let prior = visible(db, actor, id).await?;
        if text(&prior, "ownerAccountId") != actor || text(&prior, "status") == "trash" {
            return Err(StatusCode::FORBIDDEN);
        }
        if version(&prior) != q.version {
            return Err(StatusCode::CONFLICT);
        }
        Some(prior)
    } else {
        None
    };
    if let Some(row) = &old {
        group = text(row, "communityId");
    }
    if group.is_empty()
        && !old
            .as_ref()
            .is_some_and(|row| row.get_str("scheduledTaskId").is_ok())
    {
        return Err(BAD);
    }
    let roster = Audience::load(db, group).await.map_err(|_| STORAGE)?;
    if !group.is_empty() && (BASE_IDS.contains(&group) || !roster.member(actor)) {
        return Err(StatusCode::NOT_FOUND);
    }
    if old.is_none()
        && !roster.admins.iter().any(|a| a == actor)
        && (q.audience_all
            || q.audience_account_ids
                .as_ref()
                .is_some_and(|ids| ids.iter().any(|id| id != actor)))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let audience = if group.is_empty() {
        vec![actor.to_owned()]
    } else {
        roster.select(q.audience_all, q.audience_account_ids)?
    };
    let now = iso(OffsetDateTime::now_utc());
    let mut row=old.clone().unwrap_or_else(||doc!{
  "_id":Uuid::new_v4().to_string(),"baseGroupId":GROUP,"communityId":group,"ownerAccountId":actor,"status":"open","createdAtIso":&now,
  "support":[],"offers":[],"recommendations":[],"boardTasks":[],"chatAccountIds":[]
 });
    row.insert("title", q.title.trim());
    row.insert("description", q.description.trim());
    row.insert("caseType", q.case_type);
    row.insert("audienceAll", q.audience_all);
    row.insert("audienceAccountIds", &audience);
    row.insert("updatedAtIso", now);
    let mut states = row
        .get_document("memberStates")
        .cloned()
        .unwrap_or_default();
    let prior = profile_strings(&row, "participantAccountIds");
    let mut participants = Vec::new();
    let mut attention = Vec::new();
    let mut seen = HashSet::new();
    for id in audience
        .iter()
        .chain(&roster.admins)
        .map(String::as_str)
        .chain(std::iter::once(actor))
        .chain(prior.iter().map(String::as_str))
    {
        if !seen.insert(id) || text(&states, id) == "removed" {
            continue;
        }
        participants.push(id.to_owned());
        let status = old.as_ref().and_then(|v| membership(v, id).0);
        if status.is_none() {
            states.insert(id, if id == actor { "accepted" } else { "invited" });
        }
        if id != actor && matches!(status, None | Some("accepted" | "invited")) {
            attention.push(id.to_owned());
        }
    }
    row.insert("memberStates", states);
    row.insert("participantAccountIds", participants);
    row.insert("attentionAccountIds", attention);
    let record = save_record(db, CASES, row, old.as_ref(), &roster).await?;
    let action = if old.is_none() { "created" } else { "updated" }.to_owned();
    Ok(Change { record, action })
}

impl Change {
    pub fn id(&self) -> String {
        document_id(&self.record)
    }
    pub async fn notify(
        &self,
        db: &Database,
        actor: &str,
        outbox: &impl NotificationDelivery,
    ) -> Result<(), StatusCode> {
        self.notify_for(db, actor, outbox, None).await
    }
    pub async fn notify_for(
        &self,
        db: &Database,
        actor: &str,
        outbox: &impl NotificationDelivery,
        occurrence: Option<&str>,
    ) -> Result<(), StatusCode> {
        let row = &self.record;
        let ids = profile_strings(row, "participantAccountIds")
            .into_iter()
            .filter(|id| {
                id != actor && matches!(membership(row, id).0, Some("accepted" | "invited"))
            })
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(());
        }
        let mut profiles = db
            .collection::<Document>("users")
            .find(doc! {"workspaceGroupId":GROUP,"accountUserId":{"$in":ids}})
            .projection(doc! {"userId":1})
            .await
            .map_err(|_| STORAGE)?;
        let mut recipients = Vec::new();
        while let Some(p) = profiles.try_next().await.map_err(|_| STORAGE)? {
            recipients.push(text(&p, "userId").to_owned())
        }
        if recipients.is_empty() {
            return Ok(());
        }
        let id = self.id();
        let v = version(row).ok_or(STORAGE)?;
        let title = text(row, "title");
        let kind = format!("case-{}", self.action);
        let payload = BTreeMap::from([
            ("workspaceGroupId".into(), GROUP.into()),
            ("caseId".into(), id.clone()),
            ("senderUserId".into(), actor.into()),
            (
                "notification_message_key".into(),
                format!("notification.kind.{kind}.message"),
            ),
        ]);
        const QUERY: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
            .remove(b'-')
            .remove(b'.')
            .remove(b'_')
            .remove(b'*');
        let encoded = percent_encoding::utf8_percent_encode(&id, QUERY)
            .to_string()
            .replace("%20", "+");
        let click_url = format!("/game?caseId={encoded}");
        let key = if let Some(key) = occurrence {
            format!("{kind}:{key}")
        } else if self.action == "reminder" {
            format!("{kind}:{id}")
        } else {
            format!("{kind}:{id}:{v}")
        };
        outbox
            .enqueue_once(
                &key,
                &NotificationIntent {
                    r#type: kind,
                    entity_type: "case".into(),
                    entity_id: id.clone(),
                    recipient_scope: "participants".into(),
                    recipient_user_ids: recipients,
                    title: title.into(),
                    body: title.into(),
                    click_url,
                    badge_url: "/assets/logo/heart.webp".into(),
                    tag: format!("case:{id}"),
                    payload,
                    created_user: actor.into(),
                    ..Default::default()
                },
            )
            .await
            .map_err(|_| STORAGE)?;
        Ok(())
    }
}
