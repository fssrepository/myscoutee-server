use super::deleted_account_purge::AccountPurge;
use crate::domain::{
    assets::transport::{self as assets, owned as asset},
    events::transport::{self as events, owned as event},
};
use myscoutee_base::{
    common::{
        bootstrap::Error,
        transport::{Binding, JobScope, PurgeIds, Remote, UserCommand, valid_ids},
    },
    domain::accounts::service::deleted_account_purge::PurgeContext,
};

fn scope(pc: &PurgeContext) -> JobScope {
    JobScope {
        active: true,
        group_id: pc.group.clone(),
    }
}
fn user(pc: &PurgeContext) -> UserCommand {
    UserCommand {
        scope: scope(pc),
        user_id: pc.job.user_id.clone(),
    }
}

impl AccountPurge {
    fn client(&self, binding: Binding, demo: bool) -> Result<Remote<'_>, Error> {
        Ok(self
            .clients
            .as_ref()
            .and_then(|clients| clients.get(binding.name))
            .ok_or("missing privacy owner")?
            .for_mode(demo))
    }
    pub(super) async fn purge_owned(&self, pc: &mut PurgeContext) -> Result<(), Error> {
        let events = self.client(events::PRIVACY, pc.demo)?;
        let items: event::Targets = events
            .post(
                event::FIND,
                "find-owned-events-for-purge",
                2 << 20,
                8 << 20,
                &user(pc),
            )
            .await?;
        let mut ids = Vec::new();
        let mut sources = Vec::new();
        for target in items.targets {
            ids.push(target.id);
            if let Some(source) = target.source_id.filter(|s| !s.is_empty()) {
                sources.push(source)
            }
        }
        if !valid_ids(&ids) || !valid_ids(&sources) {
            return Err("invalid event targets".into());
        }
        pc.remember_owned(&sources, &[]).await?;
        if !ids.is_empty() || !pc.job.owned_event_ids.is_empty() {
            events
                .purge(
                    event::DELETE,
                    &event::Owned {
                        scope: scope(pc),
                        document_ids: ids,
                        sources: pc.job.owned_event_ids.clone(),
                    },
                )
                .await?;
        }
        pc.mark("owned-assets").await?;
        let assets = self.client(assets::PRIVACY, pc.demo)?;
        let rows: Vec<asset::AssetId> = self
            .client(asset::OWNERSHIP, pc.demo)?
            .post(
                asset::BY_OWNER,
                "by-owner",
                2 << 20,
                8 << 20,
                &asset::OwnerQuery {
                    id: pc.job.user_id.clone(),
                },
            )
            .await?;
        let ids = rows
            .into_iter()
            .map(|r| r.id.unwrap_or_default())
            .collect::<Vec<_>>();
        if !valid_ids(&ids) {
            return Err("invalid asset targets".into());
        }
        pc.remember_owned(&[], &ids).await?;
        let command = PurgeIds {
            scope: scope(pc),
            ids,
        };
        if !command.ids.is_empty() {
            assets.purge(asset::MEDIA, &command).await?;
        }
        if !pc.job.owned_asset_ids.is_empty() {
            events
                .purge(
                    event::MEMBERS,
                    &PurgeIds {
                        scope: scope(pc),
                        ids: pc.job.owned_asset_ids.clone(),
                    },
                )
                .await?;
        }
        if !command.ids.is_empty() {
            assets.purge(asset::RECORDS, &command).await?;
        }
        Ok(())
    }
    pub(super) async fn purge_resources(&self, pc: &PurgeContext) -> Result<(), Error> {
        self.client(events::PRIVACY, pc.demo)?
            .purge(
                event::RESOURCES,
                &event::Resources {
                    user: user(pc),
                    event_ids: pc.job.owned_event_ids.clone(),
                    asset_ids: pc.job.owned_asset_ids.clone(),
                },
            )
            .await
    }
}
