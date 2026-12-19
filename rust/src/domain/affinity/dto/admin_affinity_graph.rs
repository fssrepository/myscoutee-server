#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Graph {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub generated_at_iso: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub layout_version: String,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphMeta {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub generated_at_iso: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub layout_version: String,
    pub member_count: i32,
    pub link_count: i32,
    pub component_count: i32,
    pub isolated_count: i32,
    pub max_zoom: i32,
    pub tile_size: i32,
    pub node_render_budget: i32,
    pub edge_render_budget: i32,
    pub materialized: bool,
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphNeighborhood {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub generated_at_iso: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub layout_version: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub center_user_id: String,
    pub depth: i32,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphForests {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub generated_at_iso: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub layout_version: String,
    pub forest_count: i32,
    pub forest_level: i32,
    pub max_forest_level: i32,
    pub limit: i32,
    pub offset: i32,
    pub forests: Vec<GraphForest>,
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphForest {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub component_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub representative_user_id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub representative_name: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub representative_initials: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub gender: String,
    pub member_count: i32,
    pub edge_count: i32,
    pub weighted_degree: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub radius: f64,
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphTile {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub generated_at_iso: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub layout_version: String,
    pub z: i32,
    pub x: i32,
    pub y: i32,
    pub node_count: i32,
    pub edge_count: i32,
    pub truncated: bool,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphNode {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    #[serde(alias = "userId")]
    pub id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub name: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub initials: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub gender: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub city: String,
    pub age: Option<i32>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub headline: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub trait_label: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub status_text: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub profile_status: String,
    pub image: Option<String>,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub images: Vec<String>,
    pub component_id: Option<String>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub z: Option<f64>,
    pub degree: Option<i32>,
    pub weighted_degree: Option<f64>,
    pub centrality: Option<f64>,
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphEdge {
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub id: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub source: String,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub target: String,
    pub weight: f64,
    pub affinity_score: f64,
    #[serde(deserialize_with = "myscoutee_base::common::null_default")]
    pub updated_date: String,
}
