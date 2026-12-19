#[derive(serde::Serialize)]
pub struct AdminUser {
    pub id: String,
    pub name: String,
    pub initials: String,
    pub email: String,
    pub headline: String,
    pub about: String,
    pub images: Vec<String>,
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminActionRequest {
    pub admin_user_id: Option<String>,
    pub message: Option<String>,
    pub report_id: Option<String>,
    pub resolved: Option<bool>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminMonitoringState {
    pub generated_at_iso: String,
    pub source: String,
    pub health: &'static str,
    pub filter_counts: std::collections::BTreeMap<&'static str, usize>,
    pub categories: Vec<AdminMonitoringCategory>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminMonitoringCategory {
    pub key: &'static str,
    pub label_key: &'static str,
    pub summary_key: &'static str,
    pub icon: &'static str,
    pub tone: &'static str,
    pub health: &'static str,
    pub total: i64,
    pub nodes: Vec<AdminMonitoringNode>,
    pub edges: Vec<AdminMonitoringEdge>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminMonitoringNode {
    pub id: &'static str,
    pub label_key: &'static str,
    pub icon: &'static str,
    pub kind: &'static str,
    pub tone: &'static str,
    pub metrics: Vec<AdminMonitoringMetric>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminMonitoringMetric {
    pub key: &'static str,
    pub label_key: &'static str,
    pub value: i64,
    pub value_label: String,
    pub tone: &'static str,
    pub status: &'static str,
    pub detail_rows: Vec<AdminMonitoringMetricDetailRow>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminMonitoringMetricDetailRow {
    pub key: &'static str,
    pub label_key: &'static str,
    pub value_label: String,
    pub tone: &'static str,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminMonitoringEdge {
    pub from: &'static str,
    pub to: &'static str,
    pub label_key: &'static str,
    pub tone: &'static str,
    pub volume: i64,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminStatsDashboard {
    pub generated_at_iso: String,
    pub source: String,
    pub health_score: i64,
    pub health_label_key: String,
    pub health_summary_key: String,
    pub kpis: Vec<AdminStatsMetric>,
    pub segments: Vec<AdminStatsSegment>,
    pub attention: Vec<AdminStatsBreakdownItem>,
    pub top_cities: Vec<AdminStatsBreakdownItem>,
    pub top_topics: Vec<AdminStatsBreakdownItem>,
    pub timeline: Vec<AdminStatsTimelinePoint>,
    pub event_types: Vec<AdminStatsBreakdownItem>,
    pub activity_mix: Vec<AdminStatsBreakdownItem>,
    pub graph: AdminStatsGraph,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminStatsGraph {
    pub health_score: i64,
    pub health_label_key: String,
    pub insight_key: String,
    pub metrics: Vec<AdminStatsMetric>,
    pub bridge_users: Vec<AdminStatsBreakdownItem>,
    pub communities: Vec<AdminStatsBreakdownItem>,
    pub signals: Vec<AdminStatsBreakdownItem>,
    pub timeline: Vec<AdminStatsGraphTimelinePoint>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminStatsGraphTimelinePoint {
    pub date_key: String,
    pub label: String,
    pub active_edges: i64,
    pub new_edges: i64,
    pub recurring_edges: i64,
    pub weak_ties: i64,
    pub bridge_users: i64,
    pub communities: i64,
    pub network_quality: i64,
    pub cluster_quality: i64,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminStatsMetric {
    pub key: String,
    pub label_key: String,
    pub value: i64,
    pub value_label: String,
    pub caption_key: Option<String>,
    pub caption: Option<String>,
    pub icon: String,
    pub tone: String,
    pub percent: i64,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminStatsSegment {
    pub key: String,
    pub label_key: String,
    pub icon: String,
    pub total: i64,
    pub health_percent: i64,
    pub summary_key: String,
    pub summary: Option<String>,
    pub items: Vec<AdminStatsBreakdownItem>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminStatsBreakdownItem {
    pub key: String,
    pub label_key: String,
    pub label: Option<String>,
    pub value: i64,
    pub total: i64,
    pub icon: String,
    pub tone: String,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminStatsTimelinePoint {
    pub date_key: String,
    pub label: String,
    pub registrations: i64,
    pub active_users: i64,
    pub ratings: i64,
    pub events: i64,
    pub assets: i64,
    pub messages: i64,
    pub moderation: i64,
}
