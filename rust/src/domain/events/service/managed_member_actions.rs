use super::{
    activities_event_leaderboard::tournament_stage,
    activities_members::{invitation, member_event, role_of, save_member, status, text},
    activities_resources::{
        authorization_event_id, refresh_resource_metrics_for_scope, scoped_asset_request,
    },
    activity_member_replace::{MemberReplacement, manager_role},
    activity_tournament_group_counter::sync_tournament_parent,
    event_member_actions::{EventActionResult, deleted_member_fields},
    event_participation_tree::refresh_sub_event_members,
    scoped_asset_members::scoped_roster,
};
use crate::domain::{
    access::security::member_policy_facts::can_manage_members,
    assets::service::{
        asset_requests::sync_requests_from_members, asset_scoped_members::apply_scoped_member,
    },
    events::{
        document::activity_event::is_tournament_stage,
        dto::activity_members_dtos::MemberActionRequest,
    },
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{common::iso, domain::notifications::Outbox};
use time::OffsetDateTime;

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub(super) async fn can_manage_runtime(
    db: &Database,
    runtime: &str,
    actor: &str,
    workspace: &str,
    slot: Option<&Document>,
) -> Result<bool, StatusCode> {
    let parent = authorization_event_id(runtime, "");
    if runtime != parent {
        let loaded;
        let slot = if let Some(row) = slot {
            row
        } else {
            loaded = member_event(db, runtime, true).await.map_err(|_| STORAGE)?;
            &loaded
        };
        if !slot.is_empty()
            && (text(slot, "parentEventId") != parent
                || text(slot, "workspaceGroupId") != workspace)
        {
            return Ok(false);
        }
    }
    can_manage_members(db, "event", parent, actor, workspace)
        .await
        .map_err(|_| STORAGE)
}

struct ManagedAction<'a> {
    kind: &'a str,
    id: &'a str,
    actor: &'a str,
    target: &'a str,
    action: &'a str,
    runtime: Option<&'a str>,
    stage: &'a str,
    workspace: &'a str,
    owner: &'a str,
    current: &'a Document,
    stored: &'a Document,
    scoped: bool,
    can_manage: bool,
    successor: bool,
    approve_first: bool,
}

impl ManagedAction<'_> {
    async fn manages(
        &self,
        db: &Database,
        uid: &str,
        rows: &[Document],
    ) -> Result<bool, StatusCode> {
        if uid.is_empty() {
            return Ok(false);
        }
        if self.owner == uid
            || rows.iter().any(|r| {
                text(r, "userId") == uid && status(r) == "accepted" && manager_role(text(r, "role"))
            })
        {
            return Ok(true);
        }
        match self.runtime {
            Some(runtime) => can_manage_runtime(db, runtime, uid, self.workspace, None).await,
            None => Ok(false),
        }
    }

    fn organizer(&self) -> bool {
        matches!(self.action, "set-organizer-only" | "set-participant")
    }

    async fn allows_organizer(&self, db: &Database) -> Result<bool, StatusCode> {
        if self.kind == "asset" {
            return Ok(self.scoped || self.can_manage);
        }
        let Some(runtime) = self.runtime.filter(|_| self.can_manage) else {
            return Ok(false);
        };
        let event = member_event(db, runtime, true).await.map_err(|_| STORAGE)?;
        let Some(stage) = tournament_stage(&event, self.stage) else {
            return Ok(false);
        };
        if text(stage, "id") != self.stage
            || is_tournament_stage(stage)
                && matches!(
                    text(stage, "stageStatus").to_ascii_uppercase().as_str(),
                    "A" | "SR" | "F" | "S"
                )
        {
            return Ok(false);
        }
        if self.kind == "subEvent" {
            return Ok(self.id == format!("{runtime}:{}", self.stage));
        }
        Ok(stage
            .get_array("groups")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document)
            .any(|g| self.id == format!("{runtime}:{}:{}", self.stage, text(g, "id"))))
    }

    fn patch(&self, now: &str) -> Option<(Document, &'static str)> {
        let state = status(self.current);
        let own = self.actor == self.target;
        let role = text(self.current, "role");
        let managed = manager_role(role);
        let mut patch = doc! {"actionAtIso":now,"updatedDate":now,"updatedUser":self.actor};
        if self.organizer() {
            if !own || !matches!(state, "accepted" | "pending") || !self.can_manage && !self.scoped
            {
                return None;
            }
            patch.insert("organizerOnly", self.action == "set-organizer-only");
            if self.scoped {
                for k in ["role", "status", "pendingSource", "requestKind"] {
                    patch.insert(k, self.current.get(k).cloned().unwrap_or(Bson::Null));
                }
                if self.stored.is_empty() {
                    patch.extend(doc!{"syncKey":format!("asset-organizer:{}:{}",self.id,self.target),"ownerType":"asset","ownerId":self.id,"userId":self.target,
                        "createdDate":now,"createdUser":self.actor,"metAtIso":text(self.current,"metAtIso"),"metWhere":text(self.current,"metWhere")});
                }
            }
            return Some((
                patch,
                if self.action == "set-participant" {
                    "event.member.participant"
                } else {
                    "event.member.organizer-only"
                },
            ));
        }
        let invited = state == "pending" && invitation(self.current);
        let approval =
            state == "pending" && !invited && text(self.current, "requestKind") != "payment";
        let protected = self.target == self.owner
            || status(self.stored) == "accepted" && manager_role(text(self.stored, "role"));
        let owner_removal = self.action == "remove"
            && self.actor == self.owner
            && !own
            && managed
            && state == "accepted";
        let allowed = if invited {
            own && self.action == "accept"
                || self.action == "remove"
                    && (own
                        || self.can_manage
                        || self.actor == text(self.current, "invitedByUserId"))
        } else {
            approval && (self.can_manage || own && self.action == "remove")
                || self.action == "step-down-admin"
                    && own
                    && managed
                    && state == "accepted"
                    && self.successor
                || self.action == "remove"
                    && own
                    && self.kind != "asset"
                    && state == "accepted"
                    && !managed
                    && !protected
                || self.can_manage && !own && (!protected || owner_removal)
        };
        if !allowed {
            return None;
        }
        patch.extend(
            doc! {"pendingSource":Bson::Null,"requestKind":Bson::Null,"invitedByUserId":Bson::Null},
        );
        let key = match self.action {
            "accept" if invited || approval => {
                if self.approve_first {
                    patch.extend(doc!{"status":"pending","pendingSource":"member","requestKind":"approval","invitedByUserId":self.current.get("invitedByUserId")});
                } else {
                    patch.insert("status", "accepted");
                }
                "event.member.accepted"
            }
            "remove" => {
                return Some((
                    deleted_member_fields(self.actor, now),
                    "event.member.removed",
                ));
            }
            "disqualify" if state == "accepted" => {
                patch.insert("status", "disqualified");
                "event.member.disqualified"
            }
            "reinstate" if state == "disqualified" => {
                patch.insert("status", "accepted");
                "event.member.reinstated"
            }
            "promote-admin" if state == "accepted" && role != "Admin" => {
                patch.insert("role", "Admin");
                "event.member.admin-promoted"
            }
            "step-down-admin" if state == "accepted" && managed => {
                patch.insert("role", "Member");
                "event.member.admin-stepped-down"
            }
            _ => return None,
        };
        Some((patch, key))
    }
}

// Keep a single action bound to the selected membership and booking.
pub async fn apply(
    db: &Database,
    user: &Document,
    q: &MemberActionRequest,
    outbox: &Outbox<'_>,
) -> Result<(EventActionResult, Option<String>), StatusCode> {
    let kind = q.owner.kind.trim();
    let id = q.owner.id.trim();
    let actor = text(user, "userId");
    let target = q.target_user_id.trim();
    let action = q.action.trim().to_ascii_lowercase();
    let event = q.event_id.as_deref().unwrap_or_default().trim();
    let stage = q.sub_event_id.as_deref().unwrap_or_default().trim();
    let scoped = kind == "asset" && !event.is_empty() && !stage.is_empty();
    let unchanged = || Ok((EventActionResult::default(), None));
    if actor.is_empty() || id.is_empty() || target.is_empty() || action.is_empty() {
        return unchanged();
    }
    let mut filter = doc! {"ownerType":kind,"ownerId":id};
    let actors = doc! {"userId":{"$in":[actor,target]}};
    if action == "step-down-admin" || action == "accept" && actor == target && !scoped {
        filter.insert(
            "$or",
            vec![actors, doc! {"role":{"$in":["Manager","Admin"]}}],
        );
    } else {
        filter.extend(actors);
    }
    let rows: Vec<Document> = db
        .collection::<Document>("activityMembers")
        .find(filter)
        .await
        .map_err(|_| STORAGE)?
        .try_collect()
        .await
        .map_err(|_| STORAGE)?;
    let empty = Document::new();
    let stored = rows
        .iter()
        .find(|r| text(r, "userId") == target)
        .unwrap_or(&empty);
    let asset = if kind == "asset" {
        let Some(asset) = db
            .collection::<Document>("assets")
            .find_one(doc! {"assetId":id,"status":{"$ne":"T"}})
            .await
            .map_err(|_| STORAGE)?
        else {
            return unchanged();
        };
        asset
    } else {
        Document::new()
    };
    let selected = q.asset_request_id.as_deref().unwrap_or_default().trim();
    let wanted = q.target_member_id.as_deref().unwrap_or_default().trim();
    let scoped_rows;
    let existing = if scoped {
        let requests: Vec<_> = asset
            .get_array("requests")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document)
            .filter(|r| {
                !matches!(text(r, "status"), "D" | "deleted")
                    && scoped_asset_request(r, event, stage)
            })
            .cloned()
            .collect();
        let mut scope = doc! {"requests":requests};
        for k in [
            "ownerUserId",
            "ownerReleasedAtIso",
            "updatedDate",
            "createdDate",
            "title",
            "city",
        ] {
            if let Some(v) = asset.get(k) {
                scope.insert(k, v.clone());
            }
        }
        scoped_rows = scoped_roster(db, &scope, id, event, stage, selected, false, &rows)
            .await
            .map_err(|_| STORAGE)?;
        &scoped_rows
    } else {
        &rows
    };
    let Some(current) = existing.iter().find(|r| {
        if text(r, "userId") != target {
            return false;
        }
        if !scoped {
            return true;
        }
        let key = text(r, "syncKey");
        (selected.is_empty() || selected == key) && (wanted.is_empty() || wanted == key)
    }) else {
        return unchanged();
    };
    if status(current) == "deleted" {
        return unchanged();
    }
    let runtime = if scoped {
        Some(event)
    } else {
        MemberReplacement::managed_runtime(kind, id, event, stage)
    };
    let mut m = ManagedAction {
        kind,
        id,
        actor,
        target,
        action: &action,
        runtime,
        stage,
        workspace: text(user, "workspaceGroupId"),
        owner: text(&asset, "ownerUserId"),
        current,
        stored,
        scoped,
        can_manage: false,
        successor: false,
        approve_first: false,
    };
    if action == "step-down-admin" {
        let managers = Default::default();
        m.successor = existing.iter().any(|r| {
            text(r, "userId") != target
                && status(r) == "accepted"
                && manager_role(role_of(r, &asset, &managers))
        });
    }
    m.can_manage = m.manages(db, actor, &rows).await?;
    if m.organizer() && !m.allows_organizer(db).await? {
        return unchanged();
    }
    if action == "accept"
        && actor == target
        && !scoped
        && status(current) == "pending"
        && invitation(current)
    {
        m.approve_first = !m
            .manages(db, text(current, "invitedByUserId"), &rows)
            .await?;
    }
    let now = iso(OffsetDateTime::now_utc());
    let Some((patch, key)) = m.patch(&now) else {
        return unchanged();
    };
    let organizer = m.organizer();
    let changed = EventActionResult {
        changed: true,
        telemetry: Some(key),
    };
    if scoped && !organizer {
        let mut next = current.clone();
        next.extend(patch.clone());
        let Some(change) = apply_scoped_member(db, asset, event, stage, actor, &next).await? else {
            return unchanged();
        };
        change.notify(db, event, stage, actor, outbox).await?;
        if action == "remove" && !stored.is_empty() {
            save_member(db, stored, patch).await?;
        }
        return Ok((changed, Some(text(&change.after, "ownerUserId").into())));
    }
    save_member(db, stored, patch.clone()).await?;
    match kind {
        "subEvent" => refresh_sub_event_members(db, id)
            .await
            .map_err(|_| STORAGE)?,
        "group" if runtime.is_some() && !stage.is_empty() => {
            sync_tournament_parent(db, event, stage)
                .await
                .map_err(|_| STORAGE)?
        }
        "asset" if scoped => refresh_resource_metrics_for_scope(db, event, stage, actor)
            .await
            .map_err(|_| STORAGE)?,
        "asset" if !organizer => {
            let mut next = current.clone();
            next.extend(patch);
            sync_requests_from_members(db, &asset, &[next])
                .await
                .map_err(|_| STORAGE)?;
        }
        _ => {}
    }
    Ok((changed, None))
}

#[test]
fn managed_member_transitions() {
    let empty = Document::new();
    let invite = doc! {"status":"pending","pendingSource":"admin","requestKind":"invite","invitedByUserId":"peer"};
    let payment = doc! {"status":"pending","requestKind":"payment"};
    let admin = doc! {"status":"accepted","role":"Admin"};
    let member = doc! {"status":"accepted","role":"Member"};
    let mut m = ManagedAction {
        kind: "subEvent",
        id: "e:s",
        actor: "member",
        target: "member",
        action: "accept",
        runtime: Some("e"),
        stage: "s",
        workspace: "",
        owner: "",
        current: &invite,
        stored: &empty,
        scoped: false,
        can_manage: false,
        successor: false,
        approve_first: true,
    };
    let (p, _) = m.patch("now").unwrap();
    assert_eq!(text(&p, "status"), "pending");
    assert_eq!(text(&p, "requestKind"), "approval");
    assert_eq!(text(&p, "invitedByUserId"), "peer");
    m.approve_first = false;
    m.can_manage = true;
    m.current = &payment;
    assert!(m.patch("now").is_none());
    m.current = &admin;
    m.stored = &admin;
    m.action = "step-down-admin";
    assert!(m.patch("now").is_none());
    m.successor = true;
    assert_eq!(text(&m.patch("now").unwrap().0, "role"), "Member");
    m.kind = "asset";
    m.can_manage = false;
    m.current = &member;
    m.stored = &member;
    m.action = "remove";
    assert!(m.patch("now").is_none());
    m.kind = "group";
    assert_eq!(text(&m.patch("now").unwrap().0, "status"), "deleted");
}
