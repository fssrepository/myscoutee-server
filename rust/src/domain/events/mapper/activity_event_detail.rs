use super::sub_event_item_mapper::sub_event_item;
use crate::{common::dto::shared_dtos as shared, domain::events::dto::events_dtos::EventDetail};
use mongodb::{
    bson::{self, Bson, Document},
    error::Result,
};
use myscoutee_base::domain::{
    accounts::{count, profile_strings},
    media::dto::media_dtos::ImageDetailsDto,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DetailFields {
    location_coordinates: Option<shared::LocationCoordinates>,
    pricing: Option<shared::PricingConfig>,
    policies: Option<Vec<shared::PolicyItem>>,
    slot_templates: Option<Vec<shared::EventSlotTemplate>>,
    upcoming_slots: Option<Vec<shared::EventSlotOccurrence>>,
    sub_event_definitions: Option<Vec<shared::SubEventDefinition>>,
    mingle_configuration: Option<shared::MingleConfiguration>,
    current_stage: Option<shared::TournamentCurrentStage>,
    image_urls: Option<Vec<String>>,
    image_details: Option<std::collections::BTreeMap<String, ImageDetailsDto>>,
    payment_deadline_hours: Option<i64>,
    campaign_id: Option<String>,
}

pub(crate) fn detail_number(row: &Document, key: &str) -> f64 {
    match row.get(key) {
        Some(Bson::Double(n)) if n.is_finite() => *n,
        Some(Bson::Int32(n)) => f64::from(*n),
        Some(Bson::Int64(n)) => *n as f64,
        _ => 0.0,
    }
}

fn runtime_activity(row: &Document) -> i64 {
    let pending = row
        .get_array("subEvents")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .map(|item| {
            let members = if item.get_bool("optional") == Ok(true) {
                count(item, "membersPending")
            } else {
                0
            };
            members
                + count(item, "carsPending")
                + count(item, "accommodationPending")
                + count(item, "suppliesPending")
        })
        .sum();
    count(row, "activity").max(pending)
}

pub(crate) fn event_mode(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "mingle" => "Mingle",
        "tournament" => "Tournament",
        _ => "Casual",
    }
}
pub fn event_detail(
    mut row: Document,
    admin: bool,
    status: &str,
    full: bool,
) -> Result<EventDetail> {
    let mut fields = Document::new();
    for key in [
        "locationCoordinates",
        "pricing",
        "policies",
        "slotTemplates",
        "upcomingSlots",
        "subEventDefinitions",
        "mingleConfiguration",
        "currentStage",
        "imageUrls",
        "imageDetails",
        "paymentDeadlineHours",
        "campaignId",
    ] {
        if let Some(value) = row.remove(key) {
            fields.insert(key, value);
        }
    }
    let mut nested: DetailFields = bson::from_document(fields)?;
    nested.location_coordinates = nested
        .location_coordinates
        .filter(|point| point.latitude.is_some() && point.longitude.is_some());
    let mut templates = nested.slot_templates.unwrap_or_default();
    for template in &mut templates {
        template.sub_event_definitions.get_or_insert_with(Vec::new);
    }
    let slots = nested.upcoming_slots.unwrap_or_default();
    let items = row
        .get_array("subEvents")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .map(sub_event_item)
        .collect::<Result<Vec<_>>>()?;
    let text = |key: &str| row.get_str(key).unwrap_or_default().trim();
    let optional = |key: &str| (!text(key).is_empty()).then(|| text(key).to_owned());
    let present = |key: &str| !matches!(row.get(key), None | Some(Bson::Null));
    let event_type = match text("eventType") {
        "" if row.get_bool("generated") == Ok(true) => "slot",
        "" => "main",
        other => other,
    };
    let mode = event_mode(text("mode"));
    let images = nested
        .image_urls
        .unwrap_or_else(|| optional("imageUrl").into_iter().collect());
    Ok(EventDetail {
        sync_key: text("syncKey").to_owned(),
        id: text("sourceId").to_owned(),
        user_id: text("ownerUserId").to_owned(),
        r#type: if admin { "hosting" } else { "events" }.into(),
        status: status.to_owned(),
        status_before_suppression: text("statusBeforeSuppression").to_owned(),
        admin_ids: profile_strings(&row, "admins"),
        avatar: text("avatar").to_owned(),
        title: text("title").to_owned(),
        subtitle: text("subtitle").to_owned(),
        timeframe: text("timeframe").to_owned(),
        inviter: optional("inviter"),
        unread: count(&row, "unread"),
        activity: runtime_activity(&row),
        trashed_at_iso: optional("trashedAtIso"),
        creator_user_id: text("creatorUserId").to_owned(),
        creator_name: text("creatorName").to_owned(),
        creator_initials: text("creatorInitials").to_owned(),
        creator_gender: text("creatorGender").to_owned(),
        creator_city: text("creatorCity").to_owned(),
        visibility: text("visibility").to_owned(),
        blind_mode: text("blindMode").to_owned(),
        start_at_iso: text("startAtIso").to_owned(),
        end_at_iso: text("endAtIso").to_owned(),
        distance_km: present("distanceKm").then(|| detail_number(&row, "distanceKm").max(0.0)),
        image_url: text("imageUrl").to_owned(),
        source_link: text("sourceLink").to_owned(),
        location: text("location").to_owned(),
        location_coordinates: nested.location_coordinates,
        capacity_min: present("capacityMin").then(|| count(&row, "capacityMin")),
        capacity_max: present("capacityMax").then(|| count(&row, "capacityMax")),
        capacity_total: count(&row, "capacityTotal"),
        capacity_total_actual: count(&row, "capacityTotal"),
        full: full,
        auto_inviter: row.get_bool("autoInviter") == Ok(true),
        frequency: text("frequency").to_owned(),
        ticketing: row.get_bool("ticketing") == Ok(true),
        approval_required: row.get_bool("approvalRequired") == Ok(true),
        pricing: nested.pricing,
        policies_enabled: row.get_bool("policiesEnabled") == Ok(true),
        policies: nested.policies.unwrap_or_default(),
        slots_enabled: row.get_bool("slotsEnabled") == Ok(true),
        slot_templates: templates,
        parent_event_id: text("parentEventId").to_owned(),
        slot_template_id: text("slotTemplateId").to_owned(),
        generated: row.get_bool("generated") == Ok(true),
        event_type: event_type.to_owned(),
        next_slot: slots.first().cloned(),
        upcoming_slots: slots,
        accepted_members: count(&row, "acceptedMembers"),
        pending_members: count(&row, "pendingMembers"),
        accepted_member_user_ids: profile_strings(&row, "acceptedMemberUserIds"),
        pending_member_user_ids: profile_strings(&row, "pendingMemberUserIds"),
        invited_member_user_ids: profile_strings(&row, "invitedMemberUserIds"),
        pending_request_member_user_ids: profile_strings(&row, "pendingRequestMemberUserIds"),
        pending_reason: None,
        topics: profile_strings(&row, "topics"),
        sub_events_enabled: row.get_bool("subEventsEnabled") != Ok(false),
        sub_event_definitions: nested.sub_event_definitions.unwrap_or_default(),
        sub_events: items,
        mode: mode.to_owned(),
        mingle_configuration: nested.mingle_configuration,
        current_stage: nested.current_stage,
        rating: detail_number(&row, "rating"),
        boost: detail_number(&row, "boost"),
        affinity: detail_number(&row, "affinity"),
        payment_session_id: None,
        image_urls: images,
        image_details: nested.image_details,
        payment_deadline_hours: nested.payment_deadline_hours.unwrap_or(4),
        payment_deadline_enabled: row.get_bool("paymentDeadlineEnabled") != Ok(false),
        campaign_id: nested.campaign_id,
    })
}
