use super::{
    activities_members::save_member,
    activities_members::{invitation, load_event_managers, member_event, role_of, status, text},
    activities_resources::authorization_event_id,
    activity_member_page::member_request,
    event_member_actions::deleted_member_fields,
    event_member_invites::occupies_capacity,
    event_ticket::ticket_admin,
    event_vip_invitation::issue,
};
use crate::domain::{
    access::security::member_policy_facts::can_apply_event_member_action,
    events::dto::activity_members_dtos::MembersReplaceRequest,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{common::first_non_blank, domain::accounts::count};
use std::collections::{HashMap, HashSet};

pub struct MemberReplacement {
    pub kind: String,
    pub id: String,
    pub actor: String,
    pub event_id: String,
    pub sub_event_id: String,
    pub source: Document,
    pub existing: Vec<Document>,
    entries: Vec<Document>,
    pub can_manage: bool,
    current: HashMap<String, usize>,
    requested: HashMap<String, usize>,
    managers: HashSet<String>,
}

pub(super) fn manager_role(role: &str) -> bool {
    matches!(role, "Admin" | "Manager")
}

impl MemberReplacement {
    fn current(&self, uid: &str) -> Option<&Document> {
        self.current.get(uid).map(|&i| &self.existing[i])
    }
    fn requested(&self, uid: &str) -> Option<&Document> {
        self.requested.get(uid).map(|&i| &self.entries[i])
    }
    fn role<'a>(&self, row: &'a Document) -> &'a str {
        role_of(row, &self.source, &self.managers)
    }
    fn admin(&self, uid: &str) -> bool {
        ticket_admin(&self.source, uid)
            || self
                .current(uid)
                .is_some_and(|row| status(row) == "accepted" && self.role(row) == "Admin")
    }

    fn invites_only(&self) -> bool {
        if !self
            .current(&self.actor)
            .is_some_and(|m| status(m) == "accepted")
        {
            return false;
        }
        for (uid, &i) in &self.current {
            let current = &self.existing[i];
            if status(current) == "deleted" {
                continue;
            }
            let Some(next) = self.requested(uid) else {
                return false;
            };
            if status(current) != status(next)
                || self.role(current) != text(next, "role")
                || (current.get_bool("organizerOnly") == Ok(true))
                    != (next.get_bool("organizerOnly") == Ok(true))
                || ["pendingSource", "requestKind", "invitedByUserId"]
                    .iter()
                    .any(|k| text(current, k) != text(next, k))
            {
                return false;
            }
        }
        let mut added = false;
        for (uid, &i) in &self.requested {
            if self.current(uid).is_some_and(|m| status(m) != "deleted") {
                continue;
            }
            let entry = &self.entries[i];
            let (source, kind, _) = member_request(entry);
            let inviter = text(entry, "invitedByUserId");
            if source != Some("admin")
                || !matches!(kind, Some("invite" | "waitlist-invite"))
                || manager_role(text(entry, "role"))
                || !inviter.is_empty() && inviter != self.actor
            {
                return false;
            }
            added = true
        }
        added
    }

    fn valid_event(&self) -> bool {
        if !self.can_manage && !self.invites_only() {
            return false;
        }
        let creator = text(&self.source, "creatorUserId");
        for (uid, &i) in &self.current {
            let current = &self.existing[i];
            let next = self.requested(uid);
            if invitation(current) {
                if next.is_some_and(|row| status(row) == "accepted") {
                    return false;
                }
                if next.is_none()
                    && uid != &self.actor
                    && text(current, "invitedByUserId") != self.actor
                {
                    return false;
                }
            }
            if uid != creator
                && self.actor != creator
                && status(current) == "accepted"
                && self.role(current) == "Admin"
                && next.is_none_or(|row| uid != &self.actor && text(row, "role") != "Admin")
            {
                return false;
            }
        }
        if !self.admin(&self.actor) {
            for (uid, &i) in &self.requested {
                if text(&self.entries[i], "role") == "Admin"
                    && !self
                        .current(uid)
                        .is_some_and(|row| status(row) == "accepted" && self.role(row) == "Admin")
                {
                    return false;
                }
            }
        }
        true
    }

    fn valid_managed(&self) -> bool {
        for (uid, &i) in &self.current {
            let current = &self.existing[i];
            if status(current) == "deleted" {
                continue;
            }
            let next = self.requested(uid);
            if status(current) == "pending" && invitation(current) {
                if let Some(row) = next {
                    if status(row) != "pending"
                        || text(row, "pendingSource") != text(current, "pendingSource")
                        || text(row, "requestKind") != text(current, "requestKind")
                    {
                        return false;
                    }
                } else if uid != &self.actor && text(current, "invitedByUserId") != self.actor {
                    return false;
                }
                continue;
            }
            let role = self.role(current);
            let changed =
                next.is_none_or(|m| status(m) != status(current) || text(m, "role") != role);
            if changed && status(current) == "accepted" && manager_role(role) {
                return false;
            }
            if changed && !self.can_manage && (next.is_some() || uid != &self.actor) {
                return false;
            }
        }
        if self.can_manage {
            return true;
        }
        let accepted = self
            .current(&self.actor)
            .is_some_and(|m| status(m) == "accepted");
        for (uid, &i) in &self.requested {
            if self.current(uid).is_some_and(|m| status(m) != "deleted") {
                continue;
            }
            if !accepted
                || !matches!(
                    member_request(&self.entries[i]).1,
                    Some("invite" | "waitlist-invite")
                )
            {
                return false;
            }
        }
        true
    }

    fn index(&mut self) -> bool {
        let mut keys = HashMap::new();
        for (i, row) in self.existing.iter().enumerate() {
            let uid = text(row, "userId");
            if uid.is_empty() {
                continue;
            }
            self.current.insert(uid.to_owned(), i);
            let key = text(row, "syncKey");
            if !key.is_empty() {
                keys.insert(key, uid);
            }
        }
        for (i, row) in self.entries.iter().enumerate() {
            let uid = text(row, "userId");
            if uid.is_empty() {
                continue;
            }
            // A sync key cannot transfer another user's stored membership or ticket history.
            if keys.get(text(row, "id")).is_some_and(|&old| old != uid)
                || self.requested.insert(uid.to_owned(), i).is_some()
            {
                return false;
            }
        }
        true
    }

    pub(super) fn managed_runtime<'a>(
        kind: &str,
        id: &'a str,
        event: &str,
        sub: &str,
    ) -> Option<&'a str> {
        let (runtime, stage) = match kind {
            "subEvent" => id.rsplit_once(':')?,
            "group" if !event.is_empty() => {
                let scope = super::event_participation_tree::group_counter_scope(id);
                if id.contains(":group:") {
                    let (runtime, stage) = scope?;
                    if id.ends_with(":group:") {
                        return None;
                    }
                    // Generated group IDs include the stage again.
                    let root = runtime
                        .rsplit_once(':')
                        .filter(|(_, suffix)| *suffix == stage)
                        .map_or(runtime, |(root, _)| root);
                    (root, stage)
                } else if let Some(scope) = scope {
                    scope
                } else {
                    // Older groups use <event>:<stage>:<groupId>.
                    let (owner, group) = id.rsplit_once(':')?;
                    if group.is_empty() {
                        return None;
                    }
                    owner.rsplit_once(':')?
                }
            }
            _ => return None,
        };
        if runtime.is_empty()
            || stage.is_empty()
            || (!sub.is_empty() && stage != sub)
            || (!event.is_empty()
                && event != runtime
                && event != authorization_event_id(runtime, ""))
        {
            return None;
        }
        Some(runtime)
    }

    pub async fn prepare(
        db: &Database,
        user: &Document,
        q: MembersReplaceRequest,
    ) -> Result<Option<Self>, StatusCode> {
        let actor = text(user, "userId");
        let kind = q.owner.kind.trim();
        let id = q.owner.id.trim();
        if kind == "community" {
            return Err(StatusCode::METHOD_NOT_ALLOWED);
        }
        if !matches!(kind, "event" | "subEvent" | "group" | "asset") || id.is_empty() {
            return Ok(None);
        }
        if actor.is_empty() {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let storage = |_| StatusCode::SERVICE_UNAVAILABLE;
        let existing = db
            .collection::<Document>("activityMembers")
            .find(doc! {"ownerType":kind,"ownerId":id})
            .await
            .map_err(storage)?
            .try_collect()
            .await
            .map_err(storage)?;
        let mut p = Self {
            kind: kind.into(),
            id: id.into(),
            actor: actor.into(),
            event_id: q.event_id.unwrap_or_default().trim().into(),
            sub_event_id: q.sub_event_id.unwrap_or_default().trim().into(),
            source: Document::new(),
            existing,
            entries: q.members.unwrap_or_default(),
            can_manage: false,
            current: HashMap::new(),
            requested: HashMap::new(),
            managers: HashSet::new(),
        };
        if !p.index() {
            return Err(StatusCode::CONFLICT);
        }
        let workspace = text(user, "workspaceGroupId");
        if kind == "event" {
            p.source = member_event(db, id, true).await.map_err(storage)?;
            if p.source.is_empty() || text(&p.source, "workspaceGroupId") != workspace {
                return Err(StatusCode::FORBIDDEN);
            }
            p.managers = load_event_managers(db, id).await.map_err(storage)?;
            let empty = Document::new();
            p.can_manage = can_apply_event_member_action(
                db,
                "event.member.manage",
                &p.source,
                actor,
                actor,
                p.current(actor).unwrap_or(&empty),
            )
            .await
            .map_err(storage)?;
            if !p.valid_event() {
                return Err(StatusCode::FORBIDDEN);
            }
            return Ok(Some(p));
        }
        p.can_manage = p
            .current(actor)
            .is_some_and(|m| status(m) == "accepted" && manager_role(text(m, "role")));
        if kind == "asset" {
            p.source = db
                .collection::<Document>("assets")
                .find_one(doc! {"assetId":id})
                .await
                .map_err(storage)?
                .unwrap_or_default();
            p.can_manage |= text(&p.source, "ownerUserId") == actor;
        } else if kind == "subEvent" && !p.event_id.is_empty() {
            p.source = member_event(db, &p.event_id, true).await.map_err(storage)?;
        }
        if !p.can_manage
            && let Some(runtime) = Self::managed_runtime(kind, id, &p.event_id, &p.sub_event_id)
        {
            let slot = (kind == "subEvent" && p.event_id == runtime).then_some(&p.source);
            p.can_manage = super::managed_member_actions::can_manage_runtime(
                db, runtime, actor, workspace, slot,
            )
            .await?;
        }
        if !p.valid_managed() {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(Some(p))
    }
}

#[derive(Default)]
pub struct ReplacementChanges {
    pub at: String,
    pub members: Vec<Document>,
    pub removed: Vec<String>,
    pub joined: Vec<String>,
    pub departed: Vec<String>,
}
impl MemberReplacement {
    fn creator(&self) -> &str {
        match self.kind.as_str() {
            "event" | "subEvent" => text(&self.source, "creatorUserId"),
            "asset" => text(&self.source, "ownerUserId"),
            _ => "",
        }
    }

    fn build_entry(
        &self,
        entry: Option<&Document>,
        uid: &str,
        now: &str,
        creator: bool,
    ) -> Document {
        let empty = Document::new();
        let current = self.current(uid).unwrap_or(&empty);
        let key = text(current, "syncKey");
        let key = if key.is_empty() {
            uuid::Uuid::new_v4().to_string()
        } else {
            key.to_owned()
        };
        let created_by = if !current.is_empty() {
            text(current, "createdUser")
        } else if entry.is_none() {
            uid
        } else {
            self.actor.as_str()
        };
        let row = entry.unwrap_or(current);
        let (action, place) = if row.is_empty() && entry.is_none() {
            if self.kind == "asset" {
                (
                    first_non_blank([
                        text(&self.source, "updatedDate"),
                        text(&self.source, "createdDate"),
                    ])
                    .unwrap_or(now),
                    first_non_blank([text(&self.source, "city"), text(&self.source, "title")])
                        .unwrap_or_default(),
                )
            } else {
                (
                    first_non_blank([text(&self.source, "startAtIso")]).unwrap_or(now),
                    text(&self.source, "location"),
                )
            }
        } else {
            (
                first_non_blank([text(row, "actionAtIso")]).unwrap_or(now),
                text(row, "metWhere"),
            )
        };
        let mut next = doc! {"ownerType":&self.kind,"ownerId":&self.id,"userId":uid,"updatedUser":&self.actor,"updatedDate":now,"syncKey":key,"createdDate":first_non_blank([text(current,"createdDate")]).unwrap_or(now),"createdUser":created_by,
        "actionAtIso":action,"metAtIso":first_non_blank([text(row,"metAtIso")]).unwrap_or(action),"metWhere":place,"organizerOnly":row.get_bool("organizerOnly")==Ok(true),"invitedByUserId":null};
        if creator {
            next.extend(doc!{"role":if self.kind=="asset"{"Manager"}else{"Admin"},"status":"accepted","pendingSource":null,"requestKind":null,"managerGrantedByUserId":null});
            return next;
        }
        let role = text(row, "role");
        let role = if !manager_role(role) || self.kind == "asset" && role == "Admin" {
            self.role(&next)
        } else {
            role
        }
        .to_owned();
        let (source, kind, _) = member_request(row);
        next.extend(
            doc! {"role":role,"status":status(row),"pendingSource":source,"requestKind":kind},
        );
        if status(row) == "pending" {
            let inviter = text(current, "invitedByUserId");
            let by = match kind {
                _ if status(current) == "pending" && invitation(current) && !inviter.is_empty() => {
                    Some(inviter)
                }
                Some("approval") => first_non_blank([text(row, "invitedByUserId"), inviter]),
                Some("invite" | "waitlist-invite") => Some(self.actor.as_str()),
                _ => None,
            };
            next.insert("invitedByUserId", by);
        }
        if self.kind == "event" && kind == Some("invite") && !invitation(current) {
            let organizer = self.admin(&self.actor)
                || self
                    .current(&self.actor)
                    .is_some_and(|m| status(m) == "accepted" && manager_role(text(m, "role")));
            issue(
                &mut next,
                current,
                organizer,
                self.source.get("pricing"),
                now,
            );
        }
        next
    }

    pub fn build(&self, now: &str) -> Result<ReplacementChanges, StatusCode> {
        let mut changes = ReplacementChanges {
            at: now.into(),
            ..Default::default()
        };
        let owner = self.creator();
        for entry in &self.entries {
            let uid = text(entry, "userId");
            if !uid.is_empty() {
                changes
                    .members
                    .push(self.build_entry(Some(entry), uid, now, uid == owner));
            }
        }
        if !owner.is_empty() && self.requested(owner).is_none() {
            changes
                .members
                .push(self.build_entry(None, owner, now, true));
        }
        if self.kind == "event" {
            let capacity = count(&self.source, "capacityTotal");
            if capacity > 0
                && changes
                    .members
                    .iter()
                    .filter(|row| occupies_capacity(row))
                    .count() as i64
                    > capacity
            {
                return Err(StatusCode::CONFLICT);
            }
            for row in &changes.members {
                let uid = text(row, "userId");
                if status(row) == "accepted"
                    && text(row, "role") != "Admin"
                    && self.current(uid).is_none_or(|m| status(m) != "accepted")
                {
                    changes.joined.push(uid.into())
                }
            }
        }
        for old in &self.existing {
            let uid = text(old, "userId");
            if uid.is_empty()
                || uid == owner
                || self.requested(uid).is_some()
                || matches!(status(old), "removed" | "deleted" | "suppressed")
            {
                continue;
            }
            let mut patch = deleted_member_fields(&self.actor, now);
            patch.extend(doc! {"status":"removed","userId":uid,"role":text(old,"role")});
            changes.members.push(patch);
            changes.removed.push(uid.into());
            if status(old) == "accepted" {
                changes.departed.push(uid.into())
            }
        }
        Ok(changes)
    }
    pub async fn save(&self, db: &Database, c: &ReplacementChanges) -> Result<(), StatusCode> {
        let empty = Document::new();
        for patch in &c.members {
            save_member(
                db,
                self.current(text(patch, "userId")).unwrap_or(&empty),
                patch.clone(),
            )
            .await?;
        }
        Ok(())
    }
}

pub struct MemberMessages {
    pub users: Vec<String>,
    pub messages: Vec<(String, &'static str)>,
}

impl MemberReplacement {
    pub async fn refresh_parent(&self, db: &Database) -> mongodb::error::Result<()> {
        match self.kind.as_str() {
            "group" => {
                super::activity_tournament_group_counter::sync_tournament_parent(
                    db,
                    &self.event_id,
                    &self.sub_event_id,
                )
                .await
            }
            "subEvent" if !self.event_id.is_empty() && !self.sub_event_id.is_empty() => {
                super::event_participation_tree::refresh_sub_event_members(db, &self.id).await
            }
            _ => Ok(()),
        }
    }

    pub async fn finish_event(
        &self,
        db: &Database,
        c: &ReplacementChanges,
        outbox: &impl myscoutee_base::domain::notifications::NotificationDelivery,
    ) -> Result<MemberMessages, StatusCode> {
        use super::{
            event_invite_notification::notify_event_member_status,
            event_member_actions::EventMemberStatus,
            event_member_removal::{EventRemoval, removal_audience},
            event_participation_ticket::reconcile_participation,
            event_waitlist::refresh_with_waitlist,
            member_directory::profiles,
        };
        use crate::domain::payments::service::event_checkout_basket::finalize_reservation;
        let storage = |_| StatusCode::SERVICE_UNAVAILABLE;
        refresh_with_waitlist(db, &self.source, true, outbox).await?;
        for uid in &c.joined {
            finalize_reservation(db, uid, &self.id, false)
                .await
                .map_err(storage)?;
        }
        reconcile_participation(db, &self.id, None)
            .await
            .map_err(storage)?;
        super::activities_members::refresh_event_members(db, &self.id, true)
            .await
            .map_err(storage)?;
        let mut result = EventRemoval {
            change: EventMemberStatus {
                event: self.source.clone(),
                at: c.at.clone(),
                action: "removed",
                description: "removed from",
                ..Default::default()
            },
            ..Default::default()
        };
        removal_audience(db, &self.id, &mut result)
            .await
            .map_err(storage)?;
        let names = profiles(
            db,
            c.joined.iter().chain(&c.departed).cloned().collect(),
            doc! {"name":1},
        )
        .await
        .map_err(storage)?;
        let name = |uid: &String| {
            names
                .get(uid)
                .map(|p| text(p, "name"))
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| uid.clone())
        };
        let mut messages = Vec::new();
        for uid in &c.joined {
            messages.push((format!("{} joined the event.", name(uid)), "member-joined"));
        }
        for uid in &c.departed {
            result.change.name = name(uid);
            notify_event_member_status(outbox, &result.change, uid, &self.actor).await?;
            messages.push(if uid == &self.actor {
                (
                    format!("{} left the event.", result.change.name),
                    "member-left",
                )
            } else {
                (
                    format!("{} was removed from the event.", result.change.name),
                    "member-removed",
                )
            });
        }
        Ok(MemberMessages {
            users: result.chat_users,
            messages,
        })
    }
}

#[test]
fn management_matches_the_whole_runtime_and_stage() {
    let runtime = MemberReplacement::managed_runtime;
    let generated = super::activities_event_leaderboard::group_owner(
        "import:42:slot:am",
        "stage",
        "stage:group:1",
    );
    assert_eq!(
        runtime("group", &generated, "import:42:slot:am", "stage"),
        Some("import:42:slot:am")
    );
    let group = "import:42:slot:am:stage:group:1";
    assert_eq!(
        runtime("group", group, "import:42", "stage"),
        Some("import:42:slot:am")
    );
    assert_eq!(runtime("group", group, "import:42:slot:pm", "stage"), None);
    assert_eq!(runtime("group", group, "import:42", "other"), None);
    assert_eq!(
        runtime("subEvent", "import:42:other:stage", "import:42", "stage"),
        None
    );
    assert_eq!(runtime("asset", "asset-1", "import:42", ""), None);
}
