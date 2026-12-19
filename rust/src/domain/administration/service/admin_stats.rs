use super::super::dto::admin_dtos::*;
use mongodb::{Database, bson::doc, error::Result};
use myscoutee_base::common::{iso, parse_exact_instant};
use std::collections::HashMap;
use time::{Duration, OffsetDateTime};
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct StatsSnapshot {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub stats_key: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub generated_at_iso: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub active_profile_genders: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub health_score: Option<i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub health_label_key: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub health_summary_key: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub last_telemetry_stream_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub counters: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub attention: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub top_cities: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub top_topics: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub event_types: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub activity_mix: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub daily_activity: HashMap<String, HashMap<String, i64>>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub daily_active_users: HashMap<String, HashMap<String, String>>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub active_users: HashMap<String, String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub user_first_seen: HashMap<String, String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub user_activity_counts: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub departed_user_durations_days: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub profile_fill_rates: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub known_events: HashMap<String, String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub active_events: HashMap<String, String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub known_assets: HashMap<String, String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub active_assets: HashMap<String, String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub profile_status_counts: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub profile_visibility_counts: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub active_profile_users: HashMap<String, String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub graph_health_score: Option<i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub graph_health_label_key: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub graph_insight_key: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub graph_metrics: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub graph_bridge_users: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub graph_communities: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub graph_signals: HashMap<String, i64>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub daily_graph_activity: HashMap<String, HashMap<String, i64>>,
}

pub async fn dashboard(
    db: &Database,
    group: Option<&str>,
    label: impl Fn(&str) -> String,
) -> Result<AdminStatsDashboard> {
    let s = db
        .collection::<StatsSnapshot>("adminStats")
        .find_one(doc! {"statsKey":group.unwrap_or("global")})
        .projection(doc! {"userFirstSeen":0,"activityMix":0,"activeProfileGenders":0})
        .await?
        .unwrap_or_default();
    Ok(s.dashboard(OffsetDateTime::now_utc(), label))
}

impl StatsSnapshot {
    fn dashboard(
        &self,
        now: OffsetDateTime,
        label: impl Fn(&str) -> String,
    ) -> AdminStatsDashboard {
        let s = self;
        let counters = &s.counters;
        let tried_users = s.active_users.len() as i64;
        let v = &s.profile_visibility_counts;
        let public = get(v, "public");
        let friends = get(v, "friends only");
        let host = get(v, "host only");
        let active_profile_count = public + friends + host;
        let caption = label("stats.kpi.profile.visibility.caption")
            .replace("{public}", &public.to_string())
            .replace("{friends}", &friends.to_string())
            .replace("{host}", &host.to_string());
        let onboarding_profiles = get(&s.profile_status_counts, "onboarding");
        let inactive_profiles = get(&s.profile_status_counts, "inactive");
        let known_profiles = s.profile_status_counts.values().sum::<i64>().max(1);
        let (mut active_users7d, mut active_users30d, mut returning_users) = (0, 0, 0);
        let week = now - Duration::days(7);
        let month = now - Duration::days(30);
        for id in s.active_profile_users.keys() {
            if get(&s.user_activity_counts, id) > 1 {
                returning_users += 1;
            }
            if let Some(seen) = s
                .active_users
                .get(id)
                .and_then(|v| parse_exact_instant(v.trim()))
            {
                if seen >= month {
                    active_users30d += 1;
                }
                if seen >= week {
                    active_users7d += 1;
                }
            }
        }
        let new_registrations = get(counters, "profile.registered");
        let departed_users =
            get(counters, "profile.deleted").max(s.departed_user_durations_days.len() as i64);
        let median_days_before_delete = median_days(&s.departed_user_durations_days);
        let n = s.profile_fill_rates.len() as i64;
        let average_profile_fill = (s.profile_fill_rates.values().sum::<i64>() + n / 2) / n.max(1);
        let active_event_count = s.active_events.len() as i64;
        let active_asset_count = s.active_assets.len() as i64;
        let event_count = active_event_count.max(s.known_events.len() as i64);
        let asset_count = active_asset_count.max(s.known_assets.len() as i64);
        let matching_ops = get(counters, "rates.synced");
        let event_interactions = get(counters, "event.members.changed")
            + get(counters, "event.member.joined")
            + get(counters, "event.member.invited")
            + get(counters, "feedback.submitted");
        let asset_interactions = get(counters, "asset.requests.changed");
        let activities = event_count + asset_count + event_interactions + asset_interactions;
        let communication_ops =
            get(counters, "chat.message.sent") + get(counters, "admin.user.warned");
        let moderation_ops = get(counters, "feedback.submitted")
            + get(counters, "report.submitted")
            + get(counters, "admin.user.blocked")
            + get(counters, "admin.user.unblocked");
        let pressure = if s.attention.is_empty() {
            "slate"
        } else {
            "red"
        };
        let mut kpis = vec![
            stat_metric(
                "active-profiles",
                "stats.kpi.active.profiles",
                active_profile_count,
                "groups",
                "green",
                pct(active_profile_count, known_profiles),
            ),
            stat_metric(
                "onboarding-users",
                "stats.kpi.onboarding.users",
                onboarding_profiles,
                "how_to_reg",
                "gold",
                pct(onboarding_profiles, known_profiles),
            ),
            stat_metric(
                "inactive-profiles",
                "stats.kpi.inactive.profiles",
                inactive_profiles,
                "visibility_off",
                "slate",
                pct(inactive_profiles, known_profiles),
            ),
            stat_metric(
                "active-users",
                "stats.kpi.active.users",
                active_users7d,
                "person",
                "blue",
                pct(active_users7d, std::cmp::max(1, tried_users)),
            ),
            stat_metric(
                "returning-users",
                "stats.kpi.returning.users",
                returning_users,
                "repeat",
                "purple",
                pct(returning_users, std::cmp::max(1, tried_users)),
            ),
            stat_metric(
                "departed-users",
                "stats.kpi.departed.users",
                departed_users,
                "person_remove",
                "slate",
                pct(
                    departed_users,
                    std::cmp::max(1, tried_users + departed_users),
                ),
            ),
            stat_metric(
                "active-events",
                "stats.kpi.active.events",
                active_event_count,
                "event_available",
                "green",
                pct(active_event_count, 40),
            ),
            stat_metric(
                "active-assets",
                "stats.kpi.active.assets",
                active_asset_count,
                "inventory_2",
                "gold",
                pct(active_asset_count, 40),
            ),
            stat_metric(
                "moderation-pressure",
                "stats.kpi.moderation.pressure",
                moderation_ops,
                "shield",
                pressure,
                pct(moderation_ops, 80),
            ),
        ];
        kpis[0].caption = Some(caption);
        let segments = vec![
            segment(
                "community",
                "stats.segment.community",
                "person",
                tried_users,
                vec![
                    stat_item(
                        "profile.registered",
                        "stats.event.profile.registered",
                        new_registrations,
                        std::cmp::max(1, tried_users),
                        "person_add",
                        "green",
                    ),
                    stat_item(
                        "profile.active",
                        "stats.event.profile.active",
                        active_profile_count,
                        known_profiles,
                        "groups",
                        "green",
                    ),
                    stat_item(
                        "profile.onboarding",
                        "stats.event.profile.onboarding",
                        onboarding_profiles,
                        known_profiles,
                        "how_to_reg",
                        "gold",
                    ),
                    stat_item(
                        "profile.inactive",
                        "stats.event.profile.inactive",
                        inactive_profiles,
                        known_profiles,
                        "visibility_off",
                        "slate",
                    ),
                    stat_item(
                        "active-users-7d",
                        "stats.event.active.users.7d",
                        active_users7d,
                        tried_users,
                        "person",
                        "blue",
                    ),
                    stat_item(
                        "active-users-30d",
                        "stats.event.active.users.30d",
                        active_users30d,
                        tried_users,
                        "calendar_month",
                        "green",
                    ),
                    stat_item(
                        "returning-users",
                        "stats.event.returning.users",
                        returning_users,
                        tried_users,
                        "repeat",
                        "purple",
                    ),
                    stat_item(
                        "profile.deleted",
                        "stats.event.profile.deleted",
                        departed_users,
                        std::cmp::max(1, tried_users + departed_users),
                        "person_remove",
                        "slate",
                    ),
                    stat_item(
                        "deleted-median-days",
                        "stats.event.deleted.median.days",
                        median_days_before_delete,
                        std::cmp::max(1, median_days_before_delete),
                        "timer",
                        "gold",
                    ),
                    stat_item(
                        "profile-fill-average",
                        "stats.event.profile.fill.average",
                        average_profile_fill,
                        100,
                        "fact_check",
                        "gold",
                    ),
                    stat_item(
                        "tried-users",
                        "stats.event.tried.users",
                        tried_users,
                        tried_users,
                        "group",
                        "slate",
                    ),
                ],
            ),
            segment(
                "matching",
                "stats.segment.matching",
                "hub",
                matching_ops,
                vec![stat_item(
                    "rates.synced",
                    "stats.event.rates.synced",
                    get(counters, "rates.synced"),
                    matching_ops,
                    "star",
                    "gold",
                )],
            ),
            segment(
                "activities",
                "stats.segment.activities",
                "event_available",
                activities,
                vec![
                    stat_item(
                        "active-events",
                        "stats.event.active.events",
                        active_event_count,
                        activities,
                        "event_available",
                        "green",
                    ),
                    stat_item(
                        "all-events",
                        "stats.event.all.events",
                        event_count,
                        activities,
                        "event",
                        "blue",
                    ),
                    stat_item(
                        "active-assets",
                        "stats.event.active.assets",
                        active_asset_count,
                        activities,
                        "inventory_2",
                        "gold",
                    ),
                    stat_item(
                        "all-assets",
                        "stats.event.all.assets",
                        asset_count,
                        activities,
                        "category",
                        "purple",
                    ),
                    stat_item(
                        "event.members.changed",
                        "stats.event.event.members.changed",
                        event_interactions,
                        event_interactions + asset_interactions,
                        "groups",
                        "green",
                    ),
                    stat_item(
                        "asset.requests.changed",
                        "stats.event.asset.requests.changed",
                        get(counters, "asset.requests.changed"),
                        event_interactions + asset_interactions,
                        "handshake",
                        "gold",
                    ),
                ],
            ),
            segment(
                "communication",
                "stats.segment.communication",
                "chat",
                communication_ops,
                vec![
                    stat_item(
                        "chat.message.sent",
                        "stats.event.chat.message.sent",
                        get(counters, "chat.message.sent"),
                        communication_ops,
                        "forum",
                        "blue",
                    ),
                    stat_item(
                        "admin.user.warned",
                        "stats.event.admin.user.warned",
                        get(counters, "admin.user.warned"),
                        communication_ops,
                        "warning",
                        "gold",
                    ),
                ],
            ),
            segment(
                "moderation",
                "stats.segment.moderation",
                "shield",
                moderation_ops,
                vec![
                    stat_item(
                        "report.submitted",
                        "stats.event.report.submitted",
                        get(counters, "report.submitted"),
                        moderation_ops,
                        "report",
                        "red",
                    ),
                    stat_item(
                        "feedback.submitted",
                        "stats.feedback.submitted",
                        get(counters, "feedback.submitted"),
                        moderation_ops,
                        "feedback",
                        "purple",
                    ),
                    stat_item(
                        "admin.user.blocked",
                        "stats.event.admin.user.blocked",
                        get(counters, "admin.user.blocked"),
                        moderation_ops,
                        "block",
                        "red",
                    ),
                    stat_item(
                        "admin.user.unblocked",
                        "stats.event.admin.user.unblocked",
                        get(counters, "admin.user.unblocked"),
                        moderation_ops,
                        "lock_open",
                        "green",
                    ),
                ],
            ),
        ];
        let total = segments.iter().map(|x| x.total).sum::<i64>();
        let activity_mix = segments
            .iter()
            .zip(["blue", "purple", "green", "gold", "red"])
            .map(|(seg, tone)| {
                stat_item(
                    &seg.key,
                    &seg.label_key,
                    seg.total.max(0),
                    total,
                    &seg.icon,
                    tone,
                )
            })
            .collect();
        let (timeline, graph_timeline) = s.timelines(now);
        AdminStatsDashboard {
            generated_at_iso: if s.generated_at_iso.trim().is_empty() {
                iso(now)
            } else {
                s.generated_at_iso.trim().into()
            },
            source: or(&s.source, "http"),
            health_score: s.health_score.unwrap_or(100),
            health_label_key: or(&s.health_label_key, "stats.health.good"),
            health_summary_key: or(&s.health_summary_key, "stats.health.summary"),
            kpis,
            segments,
            attention: vec![],
            top_cities: top_items(&s.top_cities, "location_on", "blue", 6),
            top_topics: top_items(&s.top_topics, "local_offer", "purple", 6),
            timeline,
            event_types: top_items(&s.event_types, "category", "green", 6),
            activity_mix,
            graph: s.graph(graph_timeline, label),
        }
    }

    fn timelines(
        &self,
        now: OffsetDateTime,
    ) -> (
        Vec<AdminStatsTimelinePoint>,
        Vec<AdminStatsGraphTimelinePoint>,
    ) {
        let empty = HashMap::new();
        let mut timeline = Vec::with_capacity(14);
        let mut graph = Vec::with_capacity(14);
        for offset in (0..14).rev() {
            let d = now.date() - Duration::days(offset);
            let key = d.to_string();
            let label = format!("{} {}", &d.month().to_string()[..3], d.day());
            let a = self.daily_activity.get(&key).unwrap_or(&empty);
            let g = self.daily_graph_activity.get(&key).unwrap_or(&empty);
            timeline.push(AdminStatsTimelinePoint {
                date_key: key.clone(),
                label: label.clone(),
                registrations: get(a, "registrations"),
                active_users: self
                    .daily_active_users
                    .get(&key)
                    .map_or(0, |m| m.len() as i64),
                ratings: get(a, "ratings"),
                events: get(a, "events"),
                assets: get(a, "assets"),
                messages: get(a, "messages"),
                moderation: get(a, "moderation"),
            });
            graph.push(AdminStatsGraphTimelinePoint {
                date_key: key,
                label,
                active_edges: get(g, "activeEdges"),
                new_edges: get(g, "newEdges"),
                recurring_edges: get(g, "recurringEdges"),
                weak_ties: get(g, "weakTies"),
                bridge_users: get(g, "bridgeUsers"),
                communities: get(g, "communities"),
                network_quality: get(g, "networkQuality"),
                cluster_quality: get(g, "clusterQuality"),
            });
        }
        (timeline, graph)
    }

    fn graph(
        &self,
        timeline: Vec<AdminStatsGraphTimelinePoint>,
        label: impl Fn(&str) -> String,
    ) -> AdminStatsGraph {
        let s = self;
        let graph_health = s.graph_health_score.unwrap_or(0).clamp(0, 100);
        let users = get(&s.graph_metrics, "users");
        let edges = get(&s.graph_metrics, "edges");
        let avg_degree_tenths = get(&s.graph_metrics, "avg-degree-tenths");
        let communities = get(&s.graph_metrics, "communities");
        let bridge_users = get(&s.graph_metrics, "bridge-users");
        let network_quality = get(&s.graph_metrics, "network-quality");
        let cluster_quality = get(&s.graph_metrics, "cluster-quality");
        let female_to_male_avg_tenths = get(&s.graph_metrics, "female-to-male-avg-tenths");
        let male_to_female_avg_tenths = get(&s.graph_metrics, "male-to-female-avg-tenths");
        let available = |n: i64| {
            if n <= 0 {
                label("stats.graph.value.unavailable")
            } else {
                tenths(n)
            }
        };
        let metrics = vec![
            graph_metric(
                "graph-health",
                "stats.graph.metric.health",
                graph_health,
                format_count(graph_health),
                "monitoring",
                "green",
                graph_health,
            ),
            graph_metric(
                "graph-users",
                "stats.graph.metric.users",
                users,
                format_count(users),
                "person",
                "blue",
                pct(users, std::cmp::max(1, users)),
            ),
            graph_metric(
                "graph-edges",
                "stats.graph.metric.edges",
                edges,
                format_count(edges),
                "share",
                "purple",
                pct(edges, std::cmp::max(1, users * 3)),
            ),
            graph_metric(
                "graph-avg-degree",
                "stats.graph.metric.avg.degree",
                avg_degree_tenths,
                tenths(avg_degree_tenths),
                "hub",
                "gold",
                pct(avg_degree_tenths, 50),
            ),
            graph_metric(
                "graph-communities",
                "stats.graph.metric.communities",
                communities,
                format_count(communities),
                "bubble_chart",
                "green",
                pct(communities, std::cmp::max(1, users / 4)),
            ),
            graph_metric(
                "graph-bridges",
                "stats.graph.metric.bridges",
                bridge_users,
                format_count(bridge_users),
                "conversion_path",
                "red",
                pct(bridge_users, std::cmp::max(1, users / 8)),
            ),
            graph_metric(
                "graph-network-quality",
                "stats.graph.metric.network.quality",
                network_quality,
                ratio(network_quality),
                "ssid_chart",
                "blue",
                network_quality,
            ),
            graph_metric(
                "graph-cluster-quality",
                "stats.graph.metric.cluster.quality",
                cluster_quality,
                ratio(cluster_quality),
                "bubble_chart",
                "green",
                cluster_quality,
            ),
            graph_metric(
                "gender-female-to-male",
                "stats.graph.metric.gender.female.to.male",
                female_to_male_avg_tenths,
                available(female_to_male_avg_tenths),
                "female",
                "purple",
                pct(female_to_male_avg_tenths, 100),
            ),
            graph_metric(
                "gender-male-to-female",
                "stats.graph.metric.gender.male.to.female",
                male_to_female_avg_tenths,
                available(male_to_female_avg_tenths),
                "male",
                "gold",
                pct(male_to_female_avg_tenths, 100),
            ),
        ];
        let signals = &s.graph_signals;
        let signals = if signals.is_empty() {
            vec![]
        } else {
            vec![
                stat_item(
                    "reachability-2-hop",
                    "stats.graph.signal.reachability",
                    get(signals, "reachability-2-hop"),
                    100,
                    "travel_explore",
                    "blue",
                ),
                stat_item(
                    "weak-tie-ratio",
                    "stats.graph.signal.weak.ties",
                    get(signals, "weak-tie-ratio"),
                    100,
                    "lan",
                    "purple",
                ),
                stat_item(
                    "clustering",
                    "stats.graph.signal.clustering",
                    get(signals, "clustering"),
                    100,
                    "bubble_chart",
                    "green",
                ),
                stat_item(
                    "recurring-edge-ratio",
                    "stats.graph.signal.recurring",
                    get(signals, "recurring-edge-ratio"),
                    100,
                    "repeat",
                    "gold",
                ),
                stat_item(
                    "bridge-coverage",
                    "stats.graph.signal.bridge.coverage",
                    get(signals, "bridge-coverage"),
                    100,
                    "conversion_path",
                    "red",
                ),
                stat_item(
                    "largest-community",
                    "stats.graph.signal.largest.community",
                    get(signals, "largest-community"),
                    100,
                    "groups",
                    "slate",
                ),
                stat_item(
                    "network-quality",
                    "stats.graph.signal.network.quality",
                    get(signals, "network-quality"),
                    100,
                    "ssid_chart",
                    "blue",
                ),
                stat_item(
                    "cluster-quality",
                    "stats.graph.signal.cluster.quality",
                    get(signals, "cluster-quality"),
                    100,
                    "bubble_chart",
                    "green",
                ),
            ]
        };
        AdminStatsGraph {
            health_score: graph_health,
            health_label_key: or(&s.graph_health_label_key, "stats.graph.health.cold"),
            insight_key: or(&s.graph_insight_key, "stats.graph.insight.cold"),
            metrics,
            bridge_users: top_items(&s.graph_bridge_users, "conversion_path", "red", 8),
            communities: top_items(&s.graph_communities, "bubble_chart", "green", 8),
            signals,
            timeline,
        }
    }
}
fn get(m: &HashMap<String, i64>, key: &str) -> i64 {
    m.get(key).copied().unwrap_or_default()
}
fn or(raw: &str, fallback: &str) -> String {
    if raw.trim().is_empty() {
        fallback
    } else {
        raw.trim()
    }
    .into()
}
fn median_days(m: &HashMap<String, i64>) -> i64 {
    if m.is_empty() {
        return 0;
    }
    let mut values: Vec<_> = m.values().copied().collect();
    values.sort_unstable();
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid] + 1) / 2
    }
}
fn pct(n: i64, total: i64) -> i64 {
    let total = total.max(1);
    ((n * 100 + total / 2) / total).clamp(0, 100)
}
fn tenths(n: i64) -> String {
    format!("{:.1}", n as f64 / 10.)
}
fn ratio(n: i64) -> String {
    format!("{n}%")
}
fn format_count(n: i64) -> String {
    if n >= 1000000 {
        format!("{}M", tenths((n + 50000) / 100000))
    } else if n >= 1000 {
        format!("{}k", tenths((n + 50) / 100))
    } else {
        n.to_string()
    }
}
fn graph_metric(
    key: &str,
    label: &str,
    value: i64,
    value_label: String,
    icon: &str,
    tone: &str,
    percent: i64,
) -> AdminStatsMetric {
    AdminStatsMetric {
        key: key.into(),
        label_key: label.into(),
        value,
        value_label,
        caption: None,
        caption_key: None,
        icon: icon.into(),
        tone: tone.into(),
        percent: percent.clamp(0, 100),
    }
}
fn stat_metric(
    key: &str,
    label: &str,
    value: i64,
    icon: &str,
    tone: &str,
    percent: i64,
) -> AdminStatsMetric {
    graph_metric(key, label, value, format_count(value), icon, tone, percent)
}
fn stat_item(
    key: &str,
    label: &str,
    value: i64,
    total: i64,
    icon: &str,
    tone: &str,
) -> AdminStatsBreakdownItem {
    AdminStatsBreakdownItem {
        key: key.into(),
        label_key: label.into(),
        label: None,
        value,
        total: total.max(1),
        icon: icon.into(),
        tone: tone.into(),
    }
}
fn segment(
    key: &str,
    label: &str,
    icon: &str,
    total: i64,
    items: Vec<AdminStatsBreakdownItem>,
) -> AdminStatsSegment {
    AdminStatsSegment {
        key: key.into(),
        label_key: label.into(),
        icon: icon.into(),
        total,
        health_percent: pct(total, 120),
        summary_key: "stats.segment.summary".into(),
        summary: None,
        items,
    }
}
pub(super) fn stats_key(raw: &str) -> String {
    raw.trim().to_lowercase().replace([' ', '_'], "-")
}
fn top_items(
    m: &HashMap<String, i64>,
    icon: &str,
    tone: &str,
    limit: usize,
) -> Vec<AdminStatsBreakdownItem> {
    let total = m.values().sum();
    let mut items: Vec<_> = m.iter().collect();
    items.sort_unstable_by(|(a, v), (b, w)| w.cmp(v).then_with(|| a.cmp(b)));
    items
        .into_iter()
        .take(limit)
        .map(|(key, &n)| AdminStatsBreakdownItem {
            label: Some(key.clone()),
            ..stat_item(&stats_key(key), "", n, total, icon, tone)
        })
        .collect()
}
