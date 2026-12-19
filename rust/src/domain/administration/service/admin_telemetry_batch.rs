use super::{admin_stats::StatsSnapshot, admin_telemetry_projection::MonitoringSnapshot};
use crate::domain::{
    accounts::repository::profile_statistics as profiles, groups::api::base_groups::BASE_IDS,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database, IndexModel,
    bson::{self, Document, doc},
    error::Result,
    options::IndexOptions,
};
use myscoutee_base::{
    common::{iso, redis::StreamRecord},
    domain::administration::AdminTelemetryEvent,
};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
#[derive(Clone, Copy)]
struct Owner {
    collection: &'static str,
    key: &'static str,
    index: &'static str,
}
const STATS: Owner = Owner {
    collection: "adminStats",
    key: "statsKey",
    index: "admin_stats_key",
};
const MONITOR: Owner = Owner {
    collection: "adminMonitoring",
    key: "monitoringKey",
    index: "admin_monitoring_key",
};

pub async fn ensure_indexes(db: &Database) -> Result<()> {
    for o in [STATS, MONITOR] {
        db.collection::<Document>(o.collection)
            .create_index(
                IndexModel::builder()
                    .keys(doc! {o.key:1})
                    .options(
                        IndexOptions::builder()
                            .name(o.index.to_owned())
                            .unique(true)
                            .build(),
                    )
                    .build(),
            )
            .await?;
    }
    Ok(())
}
impl Owner {
    async fn offset(&self, db: &Database, key: &str) -> Result<String> {
        let row = db
            .collection::<Document>(self.collection)
            .find_one(doc! {self.key:key})
            .projection(doc! {"_id":0,"lastTelemetryStreamId":1})
            .await?
            .unwrap_or_default();
        Ok(row
            .get_str("lastTelemetryStreamId")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or("0-0")
            .into())
    }
    async fn save(&self, db: &Database, key: &str, expected: &str, fields: Document) -> Result<()> {
        let mut filter = doc! {self.key:key};
        if expected.is_empty() {
            filter.insert("lastTelemetryStreamId", doc! {"$in":[null,""]});
        } else {
            filter.insert("lastTelemetryStreamId", expected);
        }
        // A concurrent commit changes the offset. The unique key turns a stale upsert into a retry.
        db.collection::<Document>(self.collection)
            .update_one(filter, doc! {"$set":fields})
            .upsert(true)
            .await?;
        Ok(())
    }
}
fn order(id: &str) -> (u64, u64) {
    let (a, b) = id.split_once('-').unwrap_or_default();
    (a.parse().unwrap_or_default(), b.parse().unwrap_or_default())
}
pub(super) async fn initial_offset(db: &Database, key: &str) -> Result<String> {
    let first = STATS.offset(db, key).await?;
    let second = MONITOR.offset(db, key).await?;
    Ok(if order(&first) <= order(&second) {
        first
    } else {
        second
    })
}
#[derive(Default)]
struct Batch {
    events: Vec<AdminTelemetryEvent>,
    ids: Vec<(u64, u64)>,
}
impl Batch {
    fn after(&self, id: &str) -> &[AdminTelemetryEvent] {
        let last = order(id);
        &self.events[self.ids.partition_point(|v| *v <= last)..]
    }
}
// Resolve actors in one query for both projections. Malformed and excluded records still advance the cursor.
async fn scoped(
    db: &Database,
    key: &str,
    records: &[StreamRecord],
    stats: &str,
    monitor: &str,
) -> Result<Batch> {
    let mut events = vec![];
    let mut actors = HashSet::new();
    let first = order(stats).min(order(monitor));
    for record in records {
        let id = order(&record.id);
        if id <= first {
            continue;
        }
        let Ok(event) = serde_json::from_str::<AdminTelemetryEvent>(&record.payload) else {
            continue;
        };
        if event.event_key.trim().is_empty() {
            continue;
        }
        if !event.actor_user_id.is_empty()
            && (event.domain != "jobs" || !event.tags.contains_key("baseGroupId"))
        {
            actors.insert(event.actor_user_id.clone());
        }
        events.push((id, event));
    }
    let mut workspaces = HashMap::new();
    if !actors.is_empty() {
        let mut cur = db
            .collection::<Document>("users")
            .find(doc! {"userId":{"$in":actors.into_iter().collect::<Vec<_>>()}})
            .projection(doc! {"_id":0,"userId":1,"workspaceGroupId":1})
            .await?;
        while let Some(row) = cur.try_next().await? {
            if let (Ok(id), Ok(workspace)) =
                (row.get_str("userId"), row.get_str("workspaceGroupId"))
            {
                workspaces.insert(id.to_owned(), workspace.to_owned());
            }
        }
    }
    let mut batch = Batch::default();
    for (id, event) in events {
        let workspace = workspaces.get(&event.actor_user_id).map(String::as_str);
        if event.domain != "jobs" && workspace.is_some_and(|id| !BASE_IDS.contains(&id)) {
            continue;
        }
        if event
            .tags
            .get("baseGroupId")
            .map(String::as_str)
            .or(workspace)
            .unwrap_or("global")
            != key
        {
            continue;
        }
        batch.events.push(event);
        batch.ids.push(id);
    }
    Ok(batch)
}

pub(super) async fn apply(
    db: &Database,
    group: Option<&str>,
    records: &[StreamRecord],
    derived: bool,
    community_label: &str,
) -> Result<()> {
    let key = group.unwrap_or("global");
    let now = OffsetDateTime::now_utc();
    let has_profiles = profiles::has_admin_profiles(db, group).await?;
    if records.is_empty() && !derived && !has_profiles {
        return Ok(());
    }
    let mut s = if derived || !records.is_empty() {
        db.collection::<StatsSnapshot>(STATS.collection)
            .find_one(doc! {STATS.key:key})
            .await?
            .unwrap_or_default()
    } else {
        StatsSnapshot::default()
    };
    s.stats_key = key.to_owned();
    let mut m = if has_profiles || !records.is_empty() {
        db.collection::<MonitoringSnapshot>(MONITOR.collection)
            .find_one(doc! {MONITOR.key:key})
            .await?
            .unwrap_or_default()
    } else {
        MonitoringSnapshot::default()
    };
    let old_stats = s.last_telemetry_stream_id.clone();
    let old_monitor = m.last_telemetry_stream_id.clone();
    if let Some(row) = records.last() {
        let batch = scoped(db, key, records, &old_stats, &old_monitor).await?;
        if order(&row.id) > order(&old_stats) {
            s.apply_events(batch.after(&old_stats), now);
            s.last_telemetry_stream_id = row.id.clone();
        }
        if order(&row.id) > order(&old_monitor) {
            m.apply_events(batch.after(&old_monitor), now);
            m.last_telemetry_stream_id = row.id.clone();
        }
    }
    if derived {
        let p = profiles::read(db, group).await?;
        let graph = crate::domain::affinity::service::admin_graph_science::refresh(
            db,
            &p,
            std::mem::take(&mut s.daily_graph_activity),
            now,
            community_label,
        )
        .await?;
        s.graph_health_score = Some(graph.health);
        s.graph_health_label_key = graph.label;
        s.graph_insight_key = graph.insight;
        s.graph_metrics = graph.metrics;
        s.graph_bridge_users = graph.bridges;
        s.graph_communities = graph.communities;
        s.graph_signals = graph.signals;
        s.daily_graph_activity = graph.daily;
        s.profile_status_counts = p.status;
        s.profile_visibility_counts = p.visibility;
        s.active_profile_users = p.active;
        s.active_profile_genders = p.genders;
        s.generated_at_iso = iso(now);
        if s.last_telemetry_stream_id.is_empty() {
            s.last_telemetry_stream_id = "0-0".into();
        }
        if s.source.is_empty() {
            s.source = "http".into();
        }
        if s.health_score.is_none() {
            s.health_score = Some(100);
            s.health_label_key = "stats.health.good".into();
            s.health_summary_key = "stats.health.summary".into();
        }
    }
    if derived || s.last_telemetry_stream_id != old_stats {
        STATS
            .save(db, key, &old_stats, bson::to_document(&s)?)
            .await?;
    }
    let changed = has_profiles && m.refresh_queues(db, group).await?;
    if changed {
        m.generated_at_iso = iso(now);
        if m.source.is_empty() {
            m.source = "http".into();
        }
        if m.health.is_empty() {
            m.health = "ok".into();
        }
        if m.last_telemetry_stream_id.is_empty() {
            m.last_telemetry_stream_id = "0-0".into();
        }
    }
    if changed || m.last_telemetry_stream_id != old_monitor {
        MONITOR
            .save(db, key, &old_monitor, bson::to_document(&m)?)
            .await?;
    }
    if has_profiles {
        m.sync_profiles(db, group).await?
    }
    Ok(())
}
