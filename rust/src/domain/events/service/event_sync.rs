use super::{activities_members::text, event_join::join_snapshot, event_ownership::stored_status};
use crate::domain::{
    access::security::member_policy_facts::event_member_allowed,
    events::mapper::activity_event_detail::{detail_number, event_mode},
};
use crate::domain::{
    affinity::service::absolute_affinity::event_scores, campaigns::service::campaigns,
    events::dto::events_dtos::EventSyncRequest, groups::api::base_groups::base_id,
};
use axum::http::StatusCode;
use mongodb::bson;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{
    common::{distinct_ids, initials, mongo_id, parse_instant},
    domain::{accounts::profile_strings, media::dto::media_dtos::normalize_image_details},
};
use myscoutee_base::{
    common::{first_non_blank, iso},
    domain::{access::access_control::allows, accounts::count},
};
use time::OffsetDateTime;
use uuid::Uuid;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub struct EventSync {
    pub assigned: Vec<String>,
    pub reasons: Vec<String>,
    pub public_reasons: Vec<String>,
    pub removed: Vec<String>,
    pub id: String,
    pub actor: String,
    pub before: Option<Document>,
    pub event: Document,
    pub published: bool,
    pub unchanged: bool,
}

pub(super) fn normalize_mingle(input: &Document) -> Document {
    let bound = |key: &str, min: i32, max: i32, default: i32| {
        if input.get(key).is_none_or(|v| v == &Bson::Null) {
            default
        } else {
            (count(input, key) as i32).clamp(min, max)
        }
    };
    doc! {"groupSize":bound("groupSize",2,20,4),"plannedRounds":bound("plannedRounds",1,100,4),
    "roundDurationMinutes":bound("roundDurationMinutes",1,240,20),"breakDurationMinutes":bound("breakDurationMinutes",0,60,5),
    "requireGenderBalance":input.get_bool("requireGenderBalance")!=Ok(false)}
}

impl EventSync {
    async fn begin(
        db: &Database,
        user: &Document,
        fields: &Document,
    ) -> Result<Option<Self>, StatusCode> {
        let id = text(fields, "id");
        let actor = text(user, "userId");
        if id.is_empty() || actor.is_empty() {
            return Ok(None);
        }
        let owner = first_non_blank([text(fields, "creatorUserId"), actor]).unwrap_or(actor);
        let events = db.collection::<Document>("events");
        let before = events
            .find_one(doc! {"ownerUserId":owner,"sourceId":id})
            .await
            .map_err(|_| STORAGE)?;
        if let Some(old) = before.as_ref() {
            if text(old, "workspaceGroupId") != text(user, "workspaceGroupId")
                || !event_member_allowed(db, "event.edit", id, user)
                    .await
                    .map_err(|_| STORAGE)?
            {
                return Ok(None);
            }
        } else {
            // Membership and runtime data are addressed by sourceId across owner copies.
            if !allows(db, "event.create", actor, owner, id, &[])
                .await
                .map_err(|_| STORAGE)?
                || events
                    .find_one(doc! {"sourceId":id})
                    .projection(doc! {"_id":1})
                    .await
                    .map_err(|_| STORAGE)?
                    .is_some()
            {
                return Ok(None);
            }
        }
        let published = before.as_ref().is_some_and(|old| stored_status(old) == "A");
        let mut event = before.clone().unwrap_or_default();
        event.extend(join_snapshot(db, id).await?);
        event.extend(
            doc! {"workspaceGroupId":user.get("workspaceGroupId").cloned().unwrap_or_default(),
            "updatedUser":actor,"updatedDate":iso(OffsetDateTime::now_utc())},
        );
        if !published {
            event.extend(doc! {"creatorUserId":owner,"ownerUserId":owner,"sourceId":id})
        }
        Ok(Some(Self {
            id: id.into(),
            actor: actor.into(),
            before,
            event,
            published,
            unchanged: false,
            assigned: vec![],
            reasons: vec![],
            public_reasons: vec![],
            removed: vec![],
        }))
    }
    async fn manage_published(
        &mut self,
        db: &Database,
        fields: &Document,
    ) -> Result<(), StatusCode> {
        let Some(old) = self.before.as_ref() else {
            return Ok(());
        };
        let row = &mut self.event;
        let requested = if fields.get("capacityMax").is_none_or(|v| v == &Bson::Null) {
            old
        } else {
            fields
        };
        let accepted = count(row, "acceptedMembers");
        let total = accepted.max(count(requested, "capacityMax"));
        let ticketing =
            old.get_bool("ticketing") == Ok(true) || fields.get_bool("ticketing") == Ok(true);
        row.extend(doc!{"capacityMax":(total>0).then_some(total as i32),"capacityTotal":total as i32,"full":total>0&&accepted>=total,"ticketing":ticketing});
        self.unchanged = count(old, "capacityMax") == total
            && (old.get_bool("ticketing") == Ok(true)) == ticketing;
        if event_mode(text(old, "mode")) != "Mingle" {
            return Ok(());
        }
        let previous = old.get_document("mingleConfiguration").ok();
        let current = previous.map(normalize_mingle);
        let candidate = fields
            .get_document("mingleConfiguration")
            .ok()
            .map(normalize_mingle);
        let config = match (current, candidate) {
            (Some(mut current), Some(candidate)) => {
                let session = db
                    .collection::<Document>("activityMingleSessions")
                    .find_one(doc! {"eventId":&self.id})
                    .projection(doc! {"currentRoundNumber":1})
                    .await
                    .map_err(|_| STORAGE)?;
                let minimum = session
                    .as_ref()
                    .map(|r| count(r, "currentRoundNumber").clamp(1, 100))
                    .unwrap_or(1);
                current.insert(
                    "plannedRounds",
                    minimum.max(count(&candidate, "plannedRounds")) as i32,
                );
                Some(current)
            }
            (current, candidate) => current.or(candidate),
        };
        if let Some(config) = config {
            self.unchanged &= previous.is_some_and(|prior| {
                config.iter().all(|(key, value)| match value {
                    Bson::Int32(n) => {
                        prior.get(key).is_some_and(|v| v != &Bson::Null)
                            && detail_number(prior, key) == *n as f64
                    }
                    _ => prior.get(key) == Some(value),
                })
            });
            row.insert("mingleConfiguration", config);
        }
        Ok(())
    }
}

fn sync_date(value: &str, fallback: &str) -> String {
    if value.is_empty() {
        return fallback.to_owned();
    }
    if let Some(t) = parse_instant(value) {
        return iso(t);
    }
    let local = if value.len() == 16 {
        format!("{value}:00Z")
    } else {
        format!("{value}Z")
    };
    parse_instant(&local)
        .map(iso)
        .unwrap_or_else(|| value.to_owned())
}
fn event_frequency(value: &str) -> &'static str {
    match value.to_ascii_lowercase().as_str() {
        "custom" => "Custom",
        "daily" => "Daily",
        "weekly" => "Weekly",
        "bi-weekly" | "biweekly" => "Bi-weekly",
        "monthly" => "Monthly",
        "yearly" | "annual" | "annually" => "Yearly",
        _ => "One-time",
    }
}

impl EventSync {
    fn set_images(
        row: &mut Document,
        q: &EventSyncRequest,
        old: &Document,
    ) -> Result<(), StatusCode> {
        let mut urls = profile_strings(old, "imageUrls");
        if old.get_array("imageUrls").is_err() && !text(old, "imageUrl").is_empty() {
            urls = vec![text(old, "imageUrl").to_owned()]
        }
        if q.image_urls.is_some() || q.image_url.is_some() {
            urls = if let Some(items) = &q.image_urls {
                distinct_ids(items.iter().map(String::as_str))
            } else {
                distinct_ids(
                    q.image_url
                        .iter()
                        .chain(urls.iter().skip(1))
                        .map(String::as_str),
                )
            };
            if urls.len() > 5 {
                return Err(StatusCode::BAD_REQUEST);
            }
        }
        let previous;
        let details = if let Some(d) = &q.image_details {
            d
        } else {
            previous = old
                .get_document("imageDetails")
                .ok()
                .map(|d| bson::from_document(d.clone()))
                .transpose()
                .map_err(|_| STORAGE)?
                .unwrap_or_default();
            &previous
        };
        let details =
            normalize_image_details(details, &urls).map_err(|_| StatusCode::BAD_REQUEST)?;
        row.insert("imageUrl", urls.first().cloned().unwrap_or_default());
        row.insert("imageUrls", urls);
        row.insert(
            "imageDetails",
            bson::to_document(&details).map_err(|_| STORAGE)?,
        );
        Ok(())
    }
}

pub(super) fn event_initials(name: &str, fallback: &str) -> String {
    match name.split_whitespace().count() {
        0 => fallback.to_owned(),
        1 => name.chars().take(2).collect::<String>().to_uppercase(),
        _ => initials(name),
    }
}

fn sync_definition(
    row: &mut Document,
    old: &Document,
    user: &Document,
    fields: &Document,
    is_new: bool,
) {
    let get = |key: &str| text(fields, key);
    let inherited = |key: &str| first_non_blank([get(key), text(old, key)]).unwrap_or_default();
    let now = text(row, "updatedDate").to_owned();
    if is_new {
        row.insert("_id", format!("event:{}", text(row, "sourceId")));
        row.insert("syncKey", get("syncKey"));
        row.insert("createdDate", now.clone());
        row.insert("createdUser", text(user, "userId"));
    }
    if text(row, "syncKey").is_empty() {
        row.insert("syncKey", Uuid::new_v4().to_string());
    }
    for key in ["title", "subtitle", "timeframe"] {
        row.insert(key, get(key));
    }
    row.insert("activity", count(fields, "activity") as i32);
    row.insert("unread", count(old, "unread") as i32);
    row.insert(
        "status",
        if get("status").eq_ignore_ascii_case("DR") {
            "DR"
        } else {
            "A"
        },
    );
    let name = first_non_blank([get("creatorName"), text(user, "name")]).unwrap_or_default();
    let letters = if !get("creatorInitials").is_empty() {
        get("creatorInitials").to_owned()
    } else {
        event_initials(name, "U")
    };
    row.extend(doc!{"avatar":&letters,"creatorInitials":&letters,"creatorName":name,
 "creatorGender":first_non_blank([get("creatorGender"),text(user,"gender")]).unwrap_or_default(),
 "creatorCity":first_non_blank([get("creatorCity"),text(user,"city")]).unwrap_or_default(),
 "visibility":first_non_blank([inherited("visibility")]).unwrap_or("Public"),
 "blindMode":first_non_blank([inherited("blindMode")]).unwrap_or("Open Event")});
    let start = sync_date(
        get("startAtIso"),
        first_non_blank([text(old, "startAtIso")]).unwrap_or(&now),
    );
    let end = sync_date(get("endAtIso"), &start);
    if is_new
        || Some(end.as_str()) != first_non_blank([text(old, "endAtIso"), text(old, "startAtIso")])
    {
        row.insert("expired", false);
    }
    row.insert("startAtIso", start);
    row.insert("endAtIso", end);
    row.remove("distanceKm");
    row.insert(
        "sourceLink",
        if fields.get_str("sourceLink").is_ok() {
            get("sourceLink")
        } else {
            text(old, "sourceLink")
        },
    );
    row.insert("location", inherited("location"));
    let coords = [fields, old, user]
        .into_iter()
        .find_map(|d| d.get_document("locationCoordinates").ok());
    let geo = coords.and_then(|c| {
        let lon = c.get("longitude").filter(|v| **v != Bson::Null)?;
        let lat = c.get("latitude").filter(|v| **v != Bson::Null)?;
        Some(doc! {"type":"Point","coordinates":[lon.clone(),lat.clone()]})
    });
    row.insert("locationCoordinates", coords.cloned());
    row.insert("locationGeo", geo);
    for key in ["capacityMin", "capacityMax"] {
        row.insert(
            key,
            fields
                .get(key)
                .filter(|v| **v != Bson::Null)
                .map(|_| count(fields, key) as i32),
        );
    }
    let accepted = count(row, "acceptedMembers");
    let mut total = accepted
        .max(count(row, "capacityMax"))
        .max(count(fields, "capacityTotal"));
    if total == 0 {
        total = count(
            if row.contains_key("capacityTotal") {
                row
            } else {
                old
            },
            "capacityTotal",
        );
    }
    row.insert("capacityTotal", total as i32);
    row.insert("full", total > 0 && accepted >= total);
    for key in [
        "autoInviter",
        "ticketing",
        "approvalRequired",
        "generated",
        "paymentDeadlineEnabled",
    ] {
        row.insert(
            key,
            fields
                .get_bool(key)
                .or_else(|_| old.get_bool(key))
                .unwrap_or(key == "paymentDeadlineEnabled"),
        );
    }
    if let Ok(pricing) = fields.get_document("pricing") {
        row.insert("pricing", pricing.clone());
    }
    row.insert(
        "policiesEnabled",
        fields.get_bool("policiesEnabled") == Ok(true),
    );
    row.insert(
        "policies",
        fields.get_array("policies").cloned().unwrap_or_default(),
    );
    row.insert("topics", profile_strings(fields, "topics"));
    let parent = inherited("parentEventId");
    let slot = row.get_bool("generated") == Ok(true)
        || inherited("eventType").eq_ignore_ascii_case("slot")
        || !parent.is_empty();
    let mut templates = if !slot && fields.get_bool("slotsEnabled") == Ok(true) {
        fields
            .get_array("slotTemplates")
            .cloned()
            .unwrap_or_default()
    } else {
        vec![]
    };
    for template in templates.iter_mut().filter_map(Bson::as_document_mut) {
        if template.get_array("subEventDefinitions").is_err() {
            template.insert("subEventDefinitions", Bson::Array(vec![]));
        }
    }
    row.insert(
        "frequency",
        if templates.is_empty() {
            "One-time"
        } else {
            event_frequency(inherited("frequency"))
        },
    );
    row.insert("slotsEnabled", !templates.is_empty());
    row.insert("slotTemplates", templates);
    row.insert("parentEventId", slot.then_some(parent));
    row.insert(
        "slotTemplateId",
        slot.then_some(inherited("slotTemplateId")),
    );
    row.insert("eventType", if slot { "slot" } else { "main" });
    if slot || old.get_array("upcomingSlots").is_err() {
        row.insert("upcomingSlots", Bson::Array(vec![]));
    }
    let mode = event_mode(get("mode"));
    row.insert("mode", mode);
    row.insert(
        "mingleConfiguration",
        fields
            .get_document("mingleConfiguration")
            .ok()
            .filter(|_| mode == "Mingle")
            .map(normalize_mingle),
    );
    let definitions = fields
        .get_array("subEventDefinitions")
        .cloned()
        .unwrap_or_default();
    row.insert(
        "subEventsEnabled",
        fields.get_bool("subEventsEnabled") != Ok(false)
            && (mode == "Mingle" || !definitions.is_empty()),
    );
    row.insert("subEventDefinitions", definitions);
    row.insert("subEvents", Bson::Array(vec![]));
    row.insert("rating", detail_number(old, "rating"));
    row.insert("campaignId", first_non_blank([get("campaignId")]));
}

impl EventSync {
    pub async fn prepare(
        db: &Database,
        user: &Document,
        q: &EventSyncRequest,
    ) -> Result<Option<Self>, StatusCode> {
        let fields = bson::to_document(q).map_err(|_| StatusCode::BAD_REQUEST)?;
        let Some(mut sync) = Self::begin(db, user, &fields).await? else {
            return Ok(None);
        };
        if sync.published {
            sync.manage_published(db, &fields).await?;
            if sync.unchanged {
                sync.event = sync.before.clone().unwrap_or_default();
            }
            return Ok(Some(sync));
        }
        let empty = Document::new();
        let old = sync.before.as_ref().unwrap_or(&empty);
        Self::set_images(&mut sync.event, q, old)?;
        let row = &mut sync.event;
        sync_definition(row, old, user, &fields, sync.before.is_none());
        let group = text(user, "workspaceGroupId");
        if row.get_bool("autoInviter") == Ok(true)
            && !priority_enabled(db, group).await.map_err(|_| STORAGE)?
        {
            row.insert("autoInviter", false);
        }
        let hours = q.payment_deadline_hours.unwrap_or_else(|| {
            if old
                .get("paymentDeadlineHours")
                .is_some_and(|v| v != &Bson::Null)
            {
                detail_number(old, "paymentDeadlineHours") as i32
            } else {
                4
            }
        });
        if hours < 0 {
            return Err(StatusCode::BAD_REQUEST);
        }
        row.insert("paymentDeadlineHours", hours);
        let campaign = text(row, "campaignId");
        if !campaign.is_empty() && campaign != text(old, "campaignId") {
            campaigns::validate_event_campaign(db, user, campaign).await?;
        }
        let participants = profile_strings(row, "acceptedMemberUserIds");
        let ids = distinct_ids(
            std::iter::once(sync.actor.as_str()).chain(participants.iter().map(String::as_str)),
        );
        let (affinity, boost) = event_scores(db, row, &ids).await.map_err(|_| STORAGE)?;
        row.insert("affinity", affinity);
        row.insert("boost", boost);
        Ok(Some(sync))
    }
}

pub(super) async fn priority_enabled(db: &Database, group: &str) -> mongodb::error::Result<bool> {
    Ok(group.is_empty()
        || Some(group) == base_id("community")
        || db
            .collection::<Document>("communityGroups")
            .find_one(doc! {"_id":mongo_id::value(group),"groupType":"community"})
            .projection(doc! {"_id":1})
            .await?
            .is_none())
}

fn event_terms(row: &Document) -> Result<Document, StatusCode> {
    let fields:Document="title subtitle timeframe startAtIso endAtIso location locationCoordinates imageUrl imageUrls sourceLink capacityMin capacityMax frequency pricing policiesEnabled policies slotsEnabled slotTemplates subEventsEnabled subEventDefinitions mode mingleConfiguration visibility blindMode topics approvalRequired paymentDeadlineHours paymentDeadlineEnabled".split_whitespace().filter_map(|k|row.get(k).map(|v|(k.to_owned(),v.clone()))).collect();
    let typed: EventSyncRequest = bson::from_document(fields).map_err(|_| STORAGE)?;
    bson::to_document(&typed).map_err(|_| STORAGE)
}

fn definition_ids(row: &Document) -> Vec<String> {
    let mut ids = Vec::new();
    for source in std::iter::once(row).chain(
        row.get_array("slotTemplates")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document),
    ) {
        for (i, v) in source
            .get_array("subEventDefinitions")
            .into_iter()
            .flatten()
            .enumerate()
        {
            let id = v.as_document().map(|d| text(d, "id")).unwrap_or_default();
            ids.push(if id.is_empty() {
                format!("subevent-{}", i + 1)
            } else {
                id.to_owned()
            });
        }
    }
    distinct_ids(ids.iter().map(String::as_str))
}

fn definition_fields(row: &Document) -> Document {
    let mode = event_mode(text(row, "mode"));
    doc! {"subEventsEnabled":row.get_bool("subEventsEnabled")!=Ok(false),
    "slotsEnabled":row.get_bool("slotsEnabled")==Ok(true),"mode":mode,
    "subEventDefinitions":row.get_array("subEventDefinitions").cloned().unwrap_or_default(),
    "slotTemplates":row.get_array("slotTemplates").cloned().unwrap_or_default(),
    "mingleConfiguration":row.get_document("mingleConfiguration").ok().filter(|_|mode=="Mingle").map(normalize_mingle)}
}

impl EventSync {
    fn compare_definition(&mut self) -> Result<(), StatusCode> {
        let Some(old) = &self.before else {
            return Ok(());
        };
        if self.unchanged {
            return Ok(());
        }
        let row = &mut self.event;
        let before = event_terms(old)?;
        let after = event_terms(row)?;
        if !self.published && before != after {
            row.insert("paidTermsChangedAtIso", text(row, "updatedDate").to_owned());
            row.insert("paidTermsRefundsPending", true);
            row.insert("paidTermsChangedBy", &self.actor);
        }
        let changed = |k: &str| text(old, k) != text(row, k);
        let public = changed("title") || changed("location");
        if public
            || count(old, "capacityMin") != count(row, "capacityMin")
            || count(old, "capacityMax") != count(row, "capacityMax")
        {
            self.reasons.push("details".into());
        }
        if changed("startAtIso")
            || changed("endAtIso")
            || changed("timeframe")
            || event_frequency(text(old, "frequency")) != event_frequency(text(row, "frequency"))
        {
            self.reasons.push("schedule".into());
        }
        if definition_fields(&before) != definition_fields(&after) {
            self.reasons.push("sub-events".into());
            let keep = definition_ids(row);
            self.removed = definition_ids(old)
                .into_iter()
                .filter(|id| !keep.contains(id))
                .collect();
        }
        self.public_reasons = self
            .reasons
            .iter()
            .filter(|r| public || *r != "details")
            .cloned()
            .collect();
        Ok(())
    }
    async fn persist(&mut self, db: &Database) -> Result<(), StatusCode> {
        use mongodb::error::{ErrorKind, WriteFailure};
        let events = db.collection::<Document>("events");
        let row = &mut self.event;
        row.insert(
            "version",
            super::event_lifecycle_work::next_event_version(row),
        );
        let saved = if let Some(old) = &self.before {
            let changed: Document = row
                .iter()
                .filter(|(k, v)| k.as_str() != "_id" && old.get(k.as_str()) != Some(*v))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let mut update = doc! {"$set":changed};
            if !self.published && old.contains_key("distanceKm") {
                update.insert("$unset", doc! {"distanceKm":""});
            }
            events
                .update_one(
                    doc! {"_id":row.get("_id"),"version":old.get("version")},
                    update,
                )
                .await
                .map(|result| result.matched_count == 1)
        } else {
            events.insert_one(&*row).await.map(|_| true)
        };
        match saved {
            Ok(true) => Ok(()),
            Ok(false) => Err(StatusCode::CONFLICT),
            Err(e) if matches!(e.kind.as_ref(),ErrorKind::Write(WriteFailure::WriteError(w)) if w.code==11000) => {
                Err(StatusCode::CONFLICT)
            }
            Err(_) => Err(STORAGE),
        }
    }
}

use super::{
    activities_members::member_id,
    activities_resources::{event_resource_records, runtime_owner_query},
    activity_event_lists::preferred_rows,
    event_stage_action::{stage_group_count, total_group_count},
};
use crate::domain::events::mapper::activity_event_sub_events::runtime_stages;
use futures_util::TryStreamExt;
use mongodb::error::Result as DbResult;
use std::collections::HashMap;

fn resource_audience(rows: &[Document]) -> Vec<String> {
    let mut ids = Vec::new();
    for row in rows {
        ids.push(text(row, "assetOwnerUserId"));
        if let Ok(settings) = row.get_document("assetSettingsByType") {
            for group in settings.values().filter_map(Bson::as_document) {
                for item in group.values().filter_map(Bson::as_document) {
                    ids.push(text(item, "addedByUserId"));
                }
            }
        }
        if let Ok(entries) = row.get_document("supplyContributionEntriesByAssetId") {
            for item in entries
                .values()
                .filter_map(Bson::as_array)
                .flatten()
                .filter_map(Bson::as_document)
            {
                ids.push(text(item, "userId"));
            }
        }
    }
    distinct_ids(ids)
}

impl EventSync {
    pub async fn save(&mut self, db: &Database) -> Result<(), StatusCode> {
        if self.unchanged {
            return Ok(());
        }
        self.compare_definition()?;
        if !self.reasons.is_empty() {
            self.assigned = resource_audience(
                &event_resource_records(db, &self.id)
                    .await
                    .map_err(|_| STORAGE)?,
            );
        }
        self.persist(db).await
    }
    pub async fn sync_main_runtime(&self, db: &Database) -> DbResult<()> {
        super::activities_events::sync_main_runtime(
            db,
            &self.event,
            &iso(OffsetDateTime::now_utc()),
            &self.actor,
            false,
        )
        .await
    }
    pub async fn retire_definitions(&mut self, db: &Database) -> DbResult<()> {
        if self.removed.is_empty() {
            return Ok(());
        }
        let mut filter = runtime_owner_query(&self.id);
        filter.insert("subEventId", doc! {"$in":&self.removed});
        let patch = doc! {"$set":{"status":"D","updatedUser":&self.actor,"updatedDate":iso(OffsetDateTime::now_utc())}};
        let resources = db.collection::<Document>("activityResources");
        let rows: Vec<Document> = resources.find(filter.clone()).await?.try_collect().await?;
        self.assigned.extend(resource_audience(&rows));
        self.assigned = distinct_ids(self.assigned.iter().map(String::as_str));
        resources.update_many(filter.clone(), patch.clone()).await?;
        let stages = db.collection::<Document>("activitySubEventStageRuntime");
        let runtimes: Vec<Document> = stages
            .find(filter.clone())
            .projection(doc! {"_id":1})
            .await?
            .try_collect()
            .await?;
        if runtimes.is_empty() {
            return Ok(());
        }
        let ids: Vec<_> = runtimes.iter().map(member_id).collect();
        stages.update_many(filter, patch.clone()).await?;
        db.collection::<Document>("activitySubEventGroups")
            .update_many(doc! {"ownerId":{"$in":ids},"status":{"$ne":"D"}}, patch)
            .await?;
        Ok(())
    }
    pub async fn refresh_group_counts(&self, db: &Database) -> DbResult<()> {
        if self.reasons.is_empty() {
            return Ok(());
        }
        let coll = db.collection::<Document>("activitySubEventStageRuntime");
        let records: Vec<Document> = coll
            .find(runtime_owner_query(&self.id))
            .projection(
                doc! {"ownerId":1,"subEventId":1,"groupsCount":1,"status":1,"updatedDate":1},
            )
            .await?
            .try_collect()
            .await?;
        if records.is_empty() {
            return Ok(());
        }
        let owners = distinct_ids(
            std::iter::once(self.id.as_str()).chain(records.iter().map(|r| text(r, "ownerId"))),
        );
        let runtime_ids: Vec<_> = records.iter().map(member_id).collect();
        let rows:Vec<Document>=db.collection::<Document>("events").find(doc!{"sourceId":{"$in":owners}}).projection(doc!{"sourceId":1,"status":1,"acceptedMembers":1,"capacityMax":1,"subEventDefinitions":1,"subEvents":1,"subEventsEnabled":1,"startAtIso":1}).await?.try_collect().await?;
        let mut events = HashMap::new();
        for mut row in preferred_rows(rows) {
            row.insert("subEvents", runtime_stages(&row)?);
            events.insert(text(&row, "sourceId").to_owned(), row);
        }
        let mut groups = db
            .collection::<Document>("activitySubEventGroups")
            .find(doc! {"ownerId":{"$in":runtime_ids},"status":{"$ne":"D"}})
            .projection(doc! {"ownerId":1,"groupId":1})
            .await?;
        let mut manual = HashMap::<String, Vec<String>>::new();
        while let Some(group) = groups.try_next().await? {
            manual
                .entry(text(&group, "ownerId").into())
                .or_default()
                .push(text(&group, "groupId").into());
        }
        let now = iso(OffsetDateTime::now_utc());
        for r in records {
            let owner = text(&r, "ownerId");
            let sub = text(&r, "subEventId");
            if owner.is_empty() || sub.is_empty() {
                continue;
            }
            let Some(event) = events.get(owner).or_else(|| events.get(&self.id)) else {
                continue;
            };
            let Some(stage) = event
                .get_array("subEvents")
                .into_iter()
                .flatten()
                .filter_map(Bson::as_document)
                .find(|d| text(d, "id") == sub)
            else {
                continue;
            };
            let automatic = stage_group_count(event, stage)?;
            let total = total_group_count(
                sub,
                automatic,
                manual
                    .get(&member_id(&r))
                    .into_iter()
                    .flatten()
                    .map(String::as_str),
            );
            if r.get("groupsCount").is_none_or(|v| v == &Bson::Null)
                || detail_number(&r, "groupsCount") != total as f64
            {
                let mut patch =
                    doc! {"groupsCount":total,"updatedUser":&self.actor,"updatedDate":&now};
                if text(&r, "status").is_empty() {
                    patch.insert("status", "A");
                }
                coll.update_one(doc!{"_id":r.get("_id"),"updatedDate":r.get("updatedDate"),"status":{"$ne":"D"}},doc!{"$set":patch}).await?;
            }
        }
        Ok(())
    }
}

use super::{
    event_cancellation::EventAction, event_participation_ticket::reconcile_participation,
    event_watch::watchlist_audience,
};
use crate::domain::{
    accounts::service::user_activity_counters::refresh_event_source_counters,
    affinity::service::affinity_recompute_task::event_changed,
    content::service::content_moderation::register_event,
    email::service::scheduled_message_task::{
        schedule_event_definition_change, schedule_watchlist_change, sync_event_stage_reminders,
    },
    events::{dto::events_dtos::Event, mapper::activity_event::MappingContext},
    payments::service::{
        event_checkout_join::{event_payment, record_synced_booking},
        payment::PaymentError,
    },
};
use myscoutee_base::{
    common::redis::Client,
    domain::{
        administration::{AdminTelemetryEvent, service::admin_telemetry},
        notifications::NotificationDelivery,
    },
};

fn payment_status(error: PaymentError) -> StatusCode {
    match error {
        PaymentError::Status(s) | PaymentError::ProviderChanged(s, _) => s,
    }
}
impl EventSync {
    pub(super) fn ticketing_enabled(&self) -> bool {
        self.before
            .as_ref()
            .is_some_and(|old| old.get_bool("ticketing") != Ok(true))
            && self.event.get_bool("ticketing") == Ok(true)
    }

    fn audience(&self, snapshot: &Document) -> Vec<String> {
        let mut audience = Vec::new();
        for key in [
            "acceptedMemberUserIds",
            "pendingMemberUserIds",
            "invitedMemberUserIds",
            "pendingRequestMemberUserIds",
        ] {
            audience.extend(profile_strings(snapshot, key));
        }
        distinct_ids(
            audience
                .iter()
                .chain(&self.assigned)
                .map(String::as_str)
                .filter(|id| *id != self.actor),
        )
    }
    fn telemetry(&self, q: &EventSyncRequest) -> AdminTelemetryEvent {
        let mut tags = std::collections::BTreeMap::new();
        if let Some(city) = first_non_blank([
            q.creator_city.as_deref().unwrap_or_default(),
            q.location.as_deref().unwrap_or_default(),
        ]) {
            tags.insert("city".into(), city.into());
        }
        if let Some(topic) = first_non_blank(q.topics.iter().flatten().map(String::as_str)) {
            tags.insert("topic".into(), topic.into());
        }
        let requested = q.event_type.as_deref().unwrap_or_default().trim();
        let kind = requested.to_ascii_lowercase();
        let label = if q.generated == Some(true) {
            "Random"
        } else if kind.contains("tournament") {
            "Tournament"
        } else if kind.contains("recurring")
            || q.frequency.as_deref().is_some_and(|f| !f.trim().is_empty())
        {
            "Recurring"
        } else if q.slots_enabled == Some(true)
            || q.slot_templates.as_ref().is_some_and(|v| !v.is_empty())
        {
            "Multi-slot"
        } else if requested.is_empty() {
            "Organized"
        } else {
            requested
        };
        tags.insert("eventType".into(), label.into());
        AdminTelemetryEvent {
            event_key: "event.synced".into(),
            domain: "events".into(),
            entity_id: self.id.clone(),
            actor_user_id: self.actor.clone(),
            amount: Some(1),
            tags,
            ..Default::default()
        }
    }
}

pub async fn sync_event(
    db: &Database,
    user: &Document,
    client: &Client,
    demo: bool,
    outbox: &impl NotificationDelivery,
    q: &EventSyncRequest,
) -> Result<Option<Event>, StatusCode> {
    let Some(mut sync) = EventSync::prepare(db, user, q).await? else {
        return Ok(None);
    };
    let id = sync.id.clone();
    let actor = sync.actor.clone();
    let result = |record: Document, snapshot: Document| {
        let mut context = MappingContext {
            viewer: user.clone(),
            ..Default::default()
        };
        context.snapshots.insert(id.clone(), snapshot);
        context.event(record).map(Some).map_err(|_| STORAGE)
    };
    if sync.unchanged {
        return result(sync.event, join_snapshot(db, &id).await?);
    }
    let payment = event_payment(
        db,
        q.payment_session_id.as_deref().unwrap_or_default(),
        &actor,
        &id,
    )
    .await
    .map_err(payment_status)?;
    if q.payment_session_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        let slot = q
            .next_slot
            .as_ref()
            .and_then(|s| s.id.as_deref())
            .unwrap_or_default()
            .trim();
        if payment
            .as_ref()
            .is_none_or(|p| text(p, "slotSourceId") != slot)
        {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    sync.save(db).await?;
    if stored_status(&sync.event) != "DR" && sync.event.get_bool("generated") != Ok(true) {
        register_event(db, &sync.event).await?;
    }
    let action = EventAction {
        id: id.clone(),
        actor: actor.clone(),
        admin: true,
        before: Document::new(),
        event: sync.event.clone(),
    };
    if action.ensure_creator_admin(db).await? {
        admin_telemetry::record(
            client,
            demo,
            None,
            AdminTelemetryEvent {
                event_key: "event.members.changed".into(),
                domain: "event".into(),
                entity_id: id.clone(),
                actor_user_id: actor.clone(),
                amount: Some(1),
                ..Default::default()
            },
        )
        .await;
    }
    let snapshot = join_snapshot(db, &id).await?;
    let rows: Vec<Document> = db
        .collection::<Document>("events")
        .find(doc! {"sourceId":&id})
        .await
        .map_err(|_| STORAGE)?
        .try_collect()
        .await
        .map_err(|_| STORAGE)?;
    let saved = rows.first().unwrap_or(&sync.event).clone();
    sync.sync_main_runtime(db).await.map_err(|_| STORAGE)?;
    event_changed(db, &id, &actor).await.map_err(|_| STORAGE)?;
    sync.retire_definitions(db).await.map_err(|_| STORAGE)?;
    if !sync.reasons.is_empty() {
        schedule_event_definition_change(
            db,
            &id,
            text(&sync.event, "title"),
            &actor,
            &sync.audience(&snapshot),
            &sync.reasons,
        )
        .await
        .map_err(|_| STORAGE)?;
    }
    if !sync.public_reasons.is_empty() {
        let records = preferred_rows(rows);
        let event = records.first().unwrap_or(&saved);
        let watchers = watchlist_audience(db, event, &snapshot, &actor).await?;
        if !watchers.is_empty() {
            schedule_watchlist_change(
                db,
                &id,
                text(event, "title"),
                &actor,
                &watchers,
                &sync.public_reasons,
            )
            .await
            .map_err(|_| STORAGE)?;
        }
    }
    admin_telemetry::record(client, demo, None, sync.telemetry(q)).await;
    if !sync.published {
        sync_event_stage_reminders(db, &saved, &actor)
            .await
            .map_err(|_| STORAGE)?;
    }
    sync.refresh_group_counts(db).await.map_err(|_| STORAGE)?;
    if !sync.published || sync.ticketing_enabled() {
        reconcile_participation(db, &id, None)
            .await
            .map_err(|_| STORAGE)?;
        refresh_event_source_counters(db, &id).await?;
    }
    sync.notify_ticketing(outbox, &snapshot).await?;
    record_synced_booking(db, user, payment, q)
        .await
        .map_err(payment_status)?;
    result(saved, snapshot)
}
