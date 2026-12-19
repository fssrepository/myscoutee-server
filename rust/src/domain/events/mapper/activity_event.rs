use super::activity_event_detail::{detail_number, event_detail};
use crate::{
    common::util::distance_util::haversine_meters,
    domain::events::dto::events_dtos::{Event, EventDetail},
};
use mongodb::{
    bson::{Bson, Document},
    error::Result,
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank},
    domain::accounts::{count, profile_strings},
};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct MappingContext {
    pub viewer: Document,
    pub snapshots: HashMap<String, Document>,
    pub checkout: HashMap<String, String>,
    pub avatars: HashMap<String, String>,
    pub membership: HashMap<String, String>,
    pub pending_reasons: HashMap<String, String>,
    pub pending_kinds: HashMap<String, String>,
    pub watched: HashSet<String>,
}

fn card_value(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

pub fn distance_meters(viewer: &Document, row: &Document) -> Option<i32> {
    let meters = haversine_meters(viewer, row).or_else(|| match row.get("distanceKm") {
        Some(Bson::Double(n)) if n.is_finite() => Some(n.max(0.) * 1000.),
        Some(Bson::Int32(_) | Bson::Int64(_)) => {
            Some(detail_number(row, "distanceKm").max(0.) * 1000.)
        }
        _ => None,
    })?;
    Some((meters.round() as i64 as i32).max(0))
}

fn card_roster(snapshot: Option<&Document>, d: &mut EventDetail) {
    if let Some(s) = snapshot {
        d.admin_ids = profile_strings(s, "admins");
        if !matches!(s.get("capacityTotal"), None | Some(Bson::Null)) {
            d.capacity_total = count(s, "capacityTotal")
        }
        d.accepted_member_user_ids = profile_strings(s, "acceptedMemberUserIds");
        d.pending_member_user_ids = profile_strings(s, "pendingMemberUserIds");
        d.invited_member_user_ids = profile_strings(s, "invitedMemberUserIds");
        d.pending_request_member_user_ids = profile_strings(s, "pendingRequestMemberUserIds");
        d.accepted_members = count(s, "acceptedMembers");
        d.pending_members = count(s, "pendingMembers");
    }
    for ids in [
        &mut d.accepted_member_user_ids,
        &mut d.pending_member_user_ids,
        &mut d.invited_member_user_ids,
        &mut d.pending_request_member_user_ids,
    ] {
        *ids = distinct_ids(ids.iter().map(String::as_str));
    }
    if snapshot.is_none() {
        d.accepted_members = d
            .accepted_members
            .max(d.accepted_member_user_ids.len() as i64);
        d.pending_members = d
            .pending_members
            .max(d.pending_member_user_ids.len() as i64);
    }
    d.full |= if d.slots_enabled && !d.generated {
        d.upcoming_slots.iter().all(|slot| {
            let capacity = slot.capacity_total.unwrap_or_default();
            capacity > 0 && slot.accepted_members.unwrap_or_default() >= capacity
        })
    } else {
        d.capacity_total > 0 && d.accepted_members >= d.capacity_total
    };
    d.capacity_total = d.capacity_total.max(d.accepted_members);
}

impl MappingContext {
    pub fn event(&self, row: Document) -> Result<Event> {
        let text = |key: &str| row.get_str(key).unwrap_or_default().trim();
        let organizer = first_non_blank([text("organizerUserId"), text("creatorUserId")])
            .unwrap_or_default()
            .to_owned();
        let avatar = self
            .avatars
            .get(&organizer)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let viewer = self.viewer.get_str("userId").unwrap_or_default().trim();
        let meters = distance_meters(&self.viewer, &row).unwrap_or_default();
        let moderation = row.get_str("moderationStatus").ok().map(str::to_owned);
        let cancelled = !text("cancelledAtIso").is_empty();
        let refunds_pending = cancelled && row.get_bool("cancellationRefundsComplete") != Ok(true);
        let eligible = !viewer.is_empty()
            && profile_strings(&row, "refundEligibleUserIds")
                .iter()
                .any(|id| id == viewer);
        let full = row.get_bool("full") == Ok(true);
        let slot = text("eventType").is_empty() && !text("parentEventId").is_empty();
        let status = text("status").to_owned();
        let mut d = event_detail(row, false, &status, full)?;
        if slot {
            d.event_type = "slot".to_owned()
        }
        let snapshot = self.snapshots.get(&d.id);
        card_roster(snapshot, &mut d);
        let membership = match self
            .membership
            .get(&d.id)
            .map(|s| s.trim())
            .unwrap_or_default()
        {
            v @ ("accepted" | "pending" | "invited") => v,
            _ if snapshot.is_none() || viewer.is_empty() => "none",
            _ if d.accepted_member_user_ids.iter().any(|id| id == viewer) => "accepted",
            _ if d.pending_member_user_ids.iter().any(|id| id == viewer) => "pending",
            _ if d.invited_member_user_ids.iter().any(|id| id == viewer) => "invited",
            _ => "none",
        };
        let reason = self
            .pending_reasons
            .get(&d.id)
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .or_else(|| {
                if snapshot.is_none() || viewer.is_empty() {
                    return None;
                }
                match self.pending_kinds.get(&d.id)?.as_str() {
                    v @ ("approval" | "waitlist" | "payment") => Some(v.to_owned()),
                    "join" if d.pricing.as_ref().is_some_and(|p| p.enabled != Some(false)) => {
                        Some("payment".to_owned())
                    }
                    _ => None,
                }
            });
        let checkout = self
            .checkout
            .get(&d.id)
            .filter(|s| matches!(s.as_str(), "succeeded" | "pending" | "deleted" | "failed"))
            .cloned();
        let watched = self.watched.contains(&d.id);
        Ok(Event {
            id: card_value(d.id),
            user_id: card_value(d.user_id),
            status: d.status,
            admin_ids: d.admin_ids,
            title: d.title,
            subtitle: d.subtitle,
            timeframe: d.timeframe,
            inviter: d.inviter,
            activity: d.activity,
            creator_user_id: card_value(d.creator_user_id),
            creator_name: d.creator_name,
            creator_initials: d.creator_initials,
            creator_avatar_url: avatar,
            creator_city: d.creator_city,
            organizer_user_id: card_value(organizer),
            visibility: d.visibility,
            start_at_iso: card_value(d.start_at_iso),
            end_at_iso: card_value(d.end_at_iso),
            distance_km: f64::from(meters) / 1000.,
            image_url: d.image_url,
            location: d.location,
            capacity_min: d.capacity_min,
            capacity_max: d.capacity_max,
            capacity_total: d.capacity_total,
            full: d.full,
            event_type: d.event_type,
            mode: d.mode,
            current_stage: d.current_stage,
            ticketing: d.ticketing,
            pricing: d.pricing,
            policies_enabled: d.policies_enabled,
            policies: d.policies,
            slots_enabled: d.slots_enabled,
            slot_templates: d.slot_templates,
            next_slot: d.next_slot,
            upcoming_slots: d.upcoming_slots,
            sub_events_enabled: d.sub_events_enabled,
            sub_event_definitions: d.sub_event_definitions,
            sub_events: d.sub_events,
            accepted_members: d.accepted_members,
            pending_members: d.pending_members,
            accepted_member_user_ids: d.accepted_member_user_ids,
            pending_member_user_ids: d.pending_member_user_ids,
            invited_member_user_ids: d.invited_member_user_ids,
            pending_request_member_user_ids: d.pending_request_member_user_ids,
            pending_reason: reason,
            current_user_membership_status: membership.to_owned(),
            approval_required: d.approval_required,
            checkout_result_state: checkout,
            boost: d.boost,
            watched: watched,
            source_link: d.source_link,
            moderation_status: moderation,
            payment_deadline_hours: d.payment_deadline_hours,
            payment_deadline_enabled: d.payment_deadline_enabled,
            cancelled: cancelled,
            cancellation_refunds_pending: refunds_pending,
            can_cancel_for_full_refund: eligible,
            campaign_id: d.campaign_id,
        })
    }
}
