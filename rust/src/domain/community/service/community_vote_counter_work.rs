use super::community_case_counter_work::{Audience, Contribution, text};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
    error::Result,
};
use myscoutee_base::common::parse_exact_instant;
use std::collections::HashSet;
use time::OffsetDateTime;

impl Audience {
    pub(super) async fn vote_contribution(
        &self,
        db: &Database,
        row: &Document,
    ) -> Result<Contribution> {
        let status = text(row, "status");
        let voting = row.get_bool("voting") == Ok(true);
        let suffix = if voting { "votes" } else { "notices" };
        let mut c = Contribution {
            workspace: Some(self.id.clone()),
            bucket: format!("announcement_{status}_{suffix}"),
            ..Default::default()
        };
        let deadline = text(row, "deadlineIso");
        let open = voting
            && status == "published"
            && matches!(row.get("closedAtIso"), None | Some(Bson::Null))
            && parse_exact_instant(deadline).is_some_and(|d| d > OffsetDateTime::now_utc());
        let voted = row
            .get_array("ballots")
            .into_iter()
            .flatten()
            .filter_map(Bson::as_document)
            .map(|b| text(b, "voterAccountId"))
            .collect::<HashSet<_>>();
        let mut ids = Vec::new();
        let mut eligible = HashSet::new();
        for m in &self.accepted {
            let uid = text(m, "userId");
            if status == "published" || text(m, "role") == "Admin" {
                ids.push(uid)
            }
            if open && m.get_bool("votingEligible") == Ok(true) && !voted.contains(uid) {
                eligible.insert(uid);
            }
        }
        if ids.is_empty() {
            return Ok(c);
        }
        let mut users = db
            .collection::<Document>("users")
            .find(doc! {"workspaceGroupId":&self.id,"accountUserId":{"$in":ids}})
            .projection(doc! {"userId":1,"accountUserId":1})
            .await?;
        while let Some(u) = users.try_next().await? {
            let uid = text(&u, "userId");
            c.visible.insert(uid.to_owned());
            if eligible.contains(text(&u, "accountUserId")) {
                c.eligible.insert(uid.to_owned());
                c.expires = Some(deadline.to_owned());
            }
        }
        Ok(c)
    }
}
