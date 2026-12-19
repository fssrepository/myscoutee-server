use super::{
    activities_members::{status, sync_accepted_owner_members, text},
    event_member_invites::event_join_lock,
};
use crate::domain::{
    accounts::service::user_activity_counters::refresh_event_counters,
    events::algorithm::r#gen::event_generator_by_random::{GroupPlan, GroupTarget},
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, iso},
    domain::accounts::{count, profile_strings},
};
use std::collections::HashSet;
use time::OffsetDateTime;
const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
pub(super) const ROOM_SENDER: &str = "MyScoutee System";
const RANDOM_IMAGE: &str = "/media/public?key=images/system/random-room-default.webp";
pub(super) const TOURNAMENT_IMAGE: &str =
    "/media/public?key=images/system/tournament-room/v1/large.webp";

pub struct RoomAssignment {
    pub room: Document,
    pub members: Vec<String>,
    pub changed: bool,
}
impl RoomAssignment {
    pub fn welcome(&self, event: &Document) -> (String, &'static str) {
        if text(&self.room, "eventType") == "tournament-room" {
            let title = first_non_blank([text(event, "title")]).unwrap_or("your tournament");
            (
                format!(
                    "Welcome to your tournament group for {title}. Use this chat to coordinate with your group and follow stage updates."
                ),
                "tournament-room-welcome",
            )
        } else {
            ("Welcome! We matched you here by affinity and past interactions. Leave anytime. Set visibility to non-public in Global Settings to stop future Random Rooms.".into(),"random-room-welcome")
        }
    }
}

fn materialized_room(
    source: &Document,
    current: &Document,
    target: &GroupTarget,
    tournament: bool,
    now: &str,
) -> Document {
    let n = target.ordinal.max(1);
    let start = first_non_blank([text(source, "startAtIso"), now]).unwrap_or(now);
    let version = super::event_lifecycle_work::next_event_version(current);
    let mut row = doc! {"syncKey":format!("scheduler:random-room:{}",target.owner_id),"sourceId":&target.owner_id,"ownerUserId":null,"status":"A","admins":[],
    "avatar":"SY","title":format!("Random Room R{n}"),"subtitle":"System-generated affinity room.","timeframe":text(source,"timeframe"),"inviter":null,
    "unread":count(current,"unread") as i32,"activity":count(current,"activity") as i32,"expired":false,
    "creatorUserId":null,"organizerUserId":null,"creatorName":ROOM_SENDER,"creatorInitials":"SY","creatorGender":null,"creatorCity":null,
    "visibility":"Invitation only","blindMode":"Open Event","startAtIso":start,"endAtIso":first_non_blank([text(source,"endAtIso"),start]),
    "imageUrl":RANDOM_IMAGE,"sourceLink":null,"location":text(source,"location"),"version":version};
    row.extend(doc!{"capacityMin":target.range.min as i32,"capacityMax":target.range.max as i32,"capacityTotal":(target.range.max as i32).max(count(current,"acceptedMembers") as i32),"full":current.get_bool("full").unwrap_or(false),
 "autoInviter":false,"frequency":"One-time","ticketing":false,"approvalRequired":false,
 "pricing":null,"policiesEnabled":false,"policies":[],"slotsEnabled":false,"slotTemplates":[],
 "parentEventId":null,"slotTemplateId":null,"generated":tournament,"eventType":"random-room","upcomingSlots":[],
 "acceptedMembers":count(current,"acceptedMembers") as i32,"pendingMembers":count(current,"pendingMembers") as i32,
 "acceptedMemberUserIds":profile_strings(current,"acceptedMemberUserIds"),"pendingMemberUserIds":profile_strings(current,"pendingMemberUserIds"),
 "invitedMemberUserIds":[],"pendingRequestMemberUserIds":[],"topics":["#RandomRoom","#System"]});
    row.extend(doc!{"subEventsEnabled":false,"subEvents":[],"subEventDefinitions":[],"mode":"Casual","createdDate":first_non_blank([text(current,"createdDate"),now]),"createdUser":first_non_blank([text(current,"createdUser"),"scheduler"]),"updatedUser":"scheduler","updatedDate":now});
    for k in [
        "workspaceGroupId",
        "campaignId",
        "distanceKm",
        "locationCoordinates",
        "locationGeo",
    ] {
        row.insert(k, source.get(k));
    }
    for k in ["rating", "boost", "affinity"] {
        row.insert(
            k,
            if current.is_empty() {
                Bson::Double(0.0)
            } else {
                current.get(k).cloned().unwrap_or(Bson::Null)
            },
        );
    }
    if tournament {
        let title = first_non_blank([text(source, "title")]).unwrap_or("the parent event");
        row.extend(doc!{"avatar":TOURNAMENT_IMAGE,"imageUrl":TOURNAMENT_IMAGE,"title":format!("Tournament Group R{n}"),"subtitle":format!("Tournament group for {title}."),"organizerUserId":text(source,"creatorUserId"),"creatorName":first_non_blank([text(source,"creatorName"),ROOM_SENDER]),"parentEventId":text(source,"sourceId"),"eventType":"tournament-room","topics":["#Tournament","#Competition"],"mode":"Tournament"});
        for k in ["creatorInitials", "creatorGender", "creatorCity"] {
            row.insert(k, text(source, k));
        }
    }
    row
}

pub(super) fn exact_membership(rows: &[Document], ids: &[String]) -> (bool, Vec<String>) {
    let mut expected: HashSet<_> = ids.iter().map(String::as_str).collect();
    let mut previous = Vec::new();
    let mut exact = true;
    for m in rows {
        if matches!(status(m), "deleted" | "removed" | "suppressed") {
            continue;
        }
        let uid = text(m, "userId");
        if status(m) != "accepted" {
            exact = false;
            continue;
        }
        if !expected.remove(uid) || m.get_bool("organizerOnly") == Ok(true) {
            exact = false;
        }
        previous.push(uid.to_owned());
    }
    (exact && expected.is_empty(), previous)
}

pub async fn materialize_room(
    db: &Database,
    event: &Document,
    plan: &GroupPlan,
    tournament: bool,
) -> Result<RoomAssignment, StatusCode> {
    let id = &plan.target.owner_id;
    if id.is_empty() {
        return Err(StatusCode::CONFLICT);
    }
    let _lock = event_join_lock(id).lock().await;
    let coll = db.collection::<Document>("events");
    let current = coll
        .find_one(doc! {"syncKey":format!("scheduler:random-room:{id}")})
        .await
        .map_err(|_| STORAGE)?
        .unwrap_or_default();
    let now = iso(OffsetDateTime::now_utc());
    let mut room = materialized_room(event, &current, &plan.target, tournament, &now);
    let rows: Vec<Document> = db
        .collection::<Document>("activityMembers")
        .find(doc! {"ownerType":"event","ownerId":id})
        .await
        .map_err(|_| STORAGE)?
        .try_collect()
        .await
        .map_err(|_| STORAGE)?;
    let ids = distinct_ids(plan.members.iter().map(String::as_str));
    let (same, former) = exact_membership(&rows, &ids);
    if !same {
        sync_accepted_owner_members(db, "event", id, "scheduler", &ids, &rows, &now).await?;
        let total = (ids.len() as i32).max(count(&room, "capacityTotal") as i32);
        room.extend(doc!{"capacityTotal":total,"full":total>0&&ids.len() as i32>=total,"acceptedMembers":ids.len() as i32,"pendingMembers":0,"acceptedMemberUserIds":&ids,"pendingMemberUserIds":[]});
    }
    if current.is_empty() {
        if let Err(e) = coll.insert_one(&room).await {
            return Err(
                if matches!(e.kind.as_ref(),mongodb::error::ErrorKind::Write(mongodb::error::WriteFailure::WriteError(w)) if w.code==11000)
                {
                    StatusCode::CONFLICT
                } else {
                    STORAGE
                },
            );
        }
    } else {
        let result = coll
            .update_one(
                doc! {"_id":current.get("_id"),"version":current.get("version")},
                doc! {"$set":&room},
            )
            .await
            .map_err(|_| STORAGE)?;
        if result.matched_count == 0 {
            return Err(StatusCode::CONFLICT);
        }
    }
    if !tournament {
        if !same {
            let affected = distinct_ids(former.iter().chain(&ids).map(String::as_str));
            refresh_event_counters(db, &affected)
                .await
                .map_err(|_| STORAGE)?;
        }
        super::activities_events::sync_main_runtime(db, &room, &now, "scheduler", true)
            .await
            .map_err(|_| STORAGE)?;
    }
    Ok(RoomAssignment {
        room,
        members: ids,
        changed: !same,
    })
}
