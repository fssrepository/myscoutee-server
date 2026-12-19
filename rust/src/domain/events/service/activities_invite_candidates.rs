use super::{
    activities_members::{status, text},
    member_directory::profiles,
};
use crate::domain::{
    accounts::{
        api::rating_profiles::activity_rate_visible,
        repository::navigator_contacts::saved_candidate_ids,
    },
    affinity::api::account_ratings::single_meetings,
    events::dto::activity_invite_dtos::InviteCandidatesRequest,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::{distinct_ids, first_non_blank, iso, parse_instant},
    domain::accounts::profile_strings,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

#[derive(Default)]
struct Candidate {
    id: String,
    at: String,
    place: String,
    affinity: f64,
    met: i64,
}

fn invite_date(s: &str) -> i64 {
    parse_instant(s)
        .map(|d| d.unix_timestamp_nanos().div_euclid(1_000_000) as i64)
        .unwrap_or_default()
}

impl Candidate {
    fn member(m: &Document, now: &str) -> Self {
        Self {
            id: text(m, "userId").to_owned(),
            at: first_non_blank([text(m, "actionAtIso"), text(m, "metAtIso"), now])
                .unwrap_or_default()
                .into(),
            place: first_non_blank([text(m, "metWhere"), "Parent member"])
                .unwrap()
                .into(),
            met: invite_date(text(m, "actionAtIso")),
            ..Default::default()
        }
    }
}

struct Page {
    page: usize,
    size: usize,
    card: fn(&Document) -> Value,
}
fn owner(kind: &str) -> bool {
    matches!(kind, "event" | "asset" | "group" | "subEvent" | "community")
}
fn clean(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or_default().trim()
}

pub async fn query(
    db: &Database,
    user: &Document,
    q: InviteCandidatesRequest,
    card: fn(&Document) -> Value,
) -> Result<Value> {
    let page = Page {
        page: q.page.unwrap_or_default().max(0) as usize,
        size: q.page_size.unwrap_or(16).clamp(1, 100) as usize,
        card,
    };
    let (kind, id, actor) = (
        clean(&q.owner_type),
        clean(&q.owner_id),
        text(user, "userId"),
    );
    if !owner(kind) || id.is_empty() || actor.is_empty() {
        return Ok(page.result(vec![], 0));
    }
    if q.purpose.as_deref() == Some("payment") {
        if kind != "asset" || id != actor {
            return Ok(page.result(vec![], 0));
        }
        return page
            .payment_members(db, actor, text(user, "workspaceGroupId"))
            .await;
    }
    let rows:Vec<Document>=db.collection("activityMembers").find(doc!{"ownerType":kind,"ownerId":id})
.projection(doc!{"userId":1,"status":1,"actionAtIso":1,"metAtIso":1,"metWhere":1,"requestKind":1,"organizerOnly":1,"role":1})
.await?.try_collect().await?;
    if kind != "event"
        && !clean(&q.parent_owner_id).is_empty()
        && owner(clean(&q.parent_owner_type))
    {
        return page.parent_members(db, actor, &rows, &q).await;
    }
    page.met_candidates(db, actor, &rows, &q).await
}

impl Page {
    fn result(&self, items: Vec<Value>, total: usize) -> Value {
        json!({"items":items,"total":total.min(i32::MAX as usize),"page":self.page,"pageSize":self.size})
    }

    fn entry(&self, c: &Candidate, u: &Document) -> Value {
        let gender = if text(u, "gender") == "woman" {
            "woman"
        } else {
            "man"
        };
        let avatar = profile_strings(u, "images")
            .into_iter()
            .next()
            .unwrap_or_default();
        json!({"id":c.id,"userId":c.id,"name":text(u,"name"),"initials":text(u,"initials"),"gender":gender,
"city":text(u,"city"),"statusText":text(u,"statusText"),"role":"Member","status":"pending","pendingSource":"admin",
"requestKind":"invite","invitedByUserId":null,"invitedByActiveUser":true,"metAtIso":c.at,"actionAtIso":c.at,"metWhere":c.place,
"avatarUrl":avatar,"profile":(self.card)(u),"involvements":[],"revision":c.at,"attendanceStatus":null,"checkedInAtIso":null,
"checkedInByUserId":null,"checkedInTicketId":null,"managerGrantedByUserId":null,"organizerOnly":false,"votingEligible":false})
    }

    async fn render(&self, db: &Database, candidates: &[Candidate], total: usize) -> Result<Value> {
        let ids = distinct_ids(candidates.iter().map(|c| c.id.as_str()));
        let users = profiles(db, ids, doc! {}).await?;
        let items = candidates
            .iter()
            .filter_map(|c| users.get(&c.id).map(|u| self.entry(c, u)))
            .collect();
        Ok(self.result(items, total))
    }

    async fn payment_members(&self, db: &Database, actor: &str, workspace: &str) -> Result<Value> {
        let users = db.collection::<Document>("users");
        let filter = doc! {"workspaceGroupId":workspace,"userId":{"$ne":actor},"profileStatus":{"$nin":["deleted","blocked","inactive"]}};
        let offset = self.page * self.size;
        let mut rows = users
            .find(filter.clone())
            .sort(doc! {"name":1,"userId":1})
            .skip(offset as u64)
            .limit(self.size as i64)
            .await?;
        let mut items = Vec::new();
        while let Some(row) = rows.try_next().await? {
            items.push(self.entry(
                &Candidate {
                    id: text(&row, "userId").to_owned(),
                    ..Default::default()
                },
                &row,
            ))
        }
        let total = myscoutee_base::common::page_total(
            &users,
            filter,
            offset as u64,
            self.size as i64,
            items.len(),
        )
        .await?;
        Ok(self.result(items, total as usize))
    }

    async fn parent_members(
        &self,
        db: &Database,
        actor: &str,
        rows: &[Document],
        q: &InviteCandidatesRequest,
    ) -> Result<Value> {
        let mut exclude = vec![actor.to_owned()];
        let mut pending = q.pending_invite_user_ids.clone().unwrap_or_default();
        let mut pending_rows = HashMap::new();
        if let Some(ids) = &q.existing_member_user_ids {
            exclude.extend_from_slice(ids)
        }
        if clean(&q.owner_type) != "community" {
            for row in rows {
                let uid = text(row, "userId");
                match status(row) {
                    "accepted"
                        if q.existing_member_user_ids.is_none()
                            && row.get_bool("organizerOnly") != Ok(true) =>
                    {
                        exclude.push(uid.to_owned())
                    }
                    "pending" => {
                        if q.existing_member_user_ids.is_none() {
                            exclude.push(uid.to_owned())
                        }
                        if q.pending_invite_user_ids.is_none() {
                            pending.push(uid.to_owned())
                        }
                        pending_rows.entry(uid).or_insert(row);
                    }
                    _ => (),
                }
            }
        }
        let mut pending = distinct_ids(pending.iter().map(String::as_str));
        pending.retain(|id| id != actor);
        exclude.extend_from_slice(&pending);
        let filter = doc! {"ownerType":clean(&q.parent_owner_type),"ownerId":clean(&q.parent_owner_id),"status":"accepted",
        "userId":{"$nin":distinct_ids(exclude.iter().map(String::as_str))}};
        let members = db.collection::<Document>("activityMembers");
        let start = self.page * self.size;
        let now = iso(OffsetDateTime::now_utc());
        let mut selected: Vec<_> = pending
            .iter()
            .skip(start)
            .take(self.size)
            .map(|uid| {
                if let Some(row) = pending_rows.get(uid.as_str()) {
                    Candidate::member(row, &now)
                } else {
                    Candidate {
                        id: uid.clone(),
                        at: now.clone(),
                        place: "Pending invitation".into(),
                        ..Default::default()
                    }
                }
            })
            .collect();
        let offset = start.saturating_sub(pending.len());
        let pending_on_page = selected.len();
        let available = self.size - pending_on_page;
        if available > 0 {
            let mut parent = members
                .find(filter.clone())
                .projection(doc! {"userId":1,"actionAtIso":1,"metAtIso":1,"metWhere":1})
                .sort(doc! {"actionAtIso":-1,"userId":1})
                .skip(offset as u64)
                .limit(available as i64)
                .await?;
            while let Some(row) = parent.try_next().await? {
                selected.push(Candidate::member(&row, &now))
            }
        }
        let total = myscoutee_base::common::page_total(
            &members,
            filter,
            offset as u64,
            available as i64,
            selected.len() - pending_on_page,
        )
        .await?;
        self.render(db, &selected, total as usize + pending.len())
            .await
    }

    async fn met_candidates(
        &self,
        db: &Database,
        actor: &str,
        rows: &[Document],
        q: &InviteCandidatesRequest,
    ) -> Result<Value> {
        let now = OffsetDateTime::now_utc();
        let stamp = iso(now);
        let kind = clean(&q.owner_type);
        let mut blocked = HashSet::from([actor.to_owned()]);
        if let Some(ids) = &q.existing_member_user_ids {
            blocked.extend(distinct_ids(ids.iter().map(String::as_str)))
        }
        if kind == "asset" {
            blocked.extend(saved_candidate_ids(db, actor).await?)
        }
        let mut pending = Vec::new();
        for row in rows {
            let uid = text(row, "userId");
            match status(row) {
                "accepted" if kind == "community" || row.get_bool("organizerOnly") != Ok(true) => {
                    blocked.insert(uid.to_owned());
                }
                "pending" => {
                    blocked.insert(uid.to_owned());
                    if !uid.is_empty()
                        && uid != actor
                        && (kind != "community" || text(row, "requestKind") == "invite")
                    {
                        pending.push(Candidate::member(row, &stamp));
                    }
                }
                _ => (),
            }
        }
        pending.sort_by_key(|c| std::cmp::Reverse(c.met));
        let rates = single_meetings(db, actor).await?;
        let mut signals: Vec<Candidate> = vec![];
        let mut by_id: HashMap<String, usize> = HashMap::new();
        for rate in rates {
            let mut uid = clean(&rate.owner_user_id);
            if uid == actor {
                uid = clean(&rate.related_user_id)
            }
            if uid.is_empty() || blocked.contains(uid) {
                continue;
            }
            let at =
                first_non_blank([clean(&rate.created_date), clean(&rate.updated_date), &stamp])
                    .unwrap();
            if parse_instant(at).is_some_and(|t| t > now) {
                continue;
            }
            let c = Candidate {
                id: uid.into(),
                at: at.into(),
                place: first_non_blank([clean(&rate.event_name), "Met on MyScoutee"])
                    .unwrap()
                    .into(),
                affinity: rate.affinity_score.unwrap_or_default().max(0.0),
                met: invite_date(at),
            };
            if let Some(&i) = by_id.get(uid) {
                let prev = &signals[i];
                if c.met > prev.met || c.met == prev.met && c.affinity > prev.affinity {
                    signals[i] = c
                }
            } else {
                by_id.insert(uid.into(), signals.len());
                signals.push(c)
            }
        }
        let relevant = clean(&q.sort) == "relevant";
        signals.sort_by(|a, b| {
            let dates = b.met.cmp(&a.met);
            let scores = b.affinity.total_cmp(&a.affinity);
            if relevant {
                scores.then(dates)
            } else {
                dates.then(scores)
            }
        });
        pending.extend(signals);
        let ids = distinct_ids(pending.iter().map(|c| c.id.as_str()));
        let users=profiles(db,ids,doc!{"operator":1,"profileStatus":1,"status":1,"name":1,"age":1,"images":1,"locationCoordinates":1}).await?;
        pending.retain(|c| users.get(&c.id).is_some_and(activity_rate_visible));
        let start = pending.len().min(self.page * self.size);
        self.render(
            db,
            &pending[start..pending.len().min(start + self.size)],
            pending.len(),
        )
        .await
    }
}
