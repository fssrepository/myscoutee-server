pub struct Edge {
    pub left: String,
    pub right: String,
    pub weight: f64,
}

#[derive(Default)]
pub struct GraphSnapshot {
    pub users: Vec<String>,
    pub edges: Vec<Edge>,
}
