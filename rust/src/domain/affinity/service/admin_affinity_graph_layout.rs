use super::super::dto::admin_affinity_graph::*;
use super::{
    absolute_affinity::{number, text},
    admin_affinity_graph::*,
};
use futures_util::TryStreamExt;
use mongodb::{
    Database, IndexModel,
    bson::{self, Document, doc},
    error::Result,
    options::IndexOptions,
};
use myscoutee_base::common::{iso, trimmed_strings};
use serde_json::{Value, json};
use std::collections::HashMap;
use time::OffsetDateTime;
const LAYOUTS: &str = "adminAffinityGraphLayouts";
const NODES: &str = "adminAffinityGraphNodes";
const EDGES: &str = "adminAffinityGraphEdges";
const FORESTS: &str = "adminAffinityGraphForests";

pub async fn ensure_indexes(db: &Database) -> Result<()> {
    db.collection::<Document>("adminAffinityGraphEdges")
        .create_indexes(
            [
                (
                    "admin_affinity_graph_edge_layout_pair",
                    doc! {"layoutVersion":1,"sourceUserId":1,"targetUserId":1},
                    true,
                ),
                (
                    "admin_affinity_graph_edge_layout_source",
                    doc! {"layoutVersion":1,"sourceUserId":1},
                    false,
                ),
                (
                    "admin_affinity_graph_edge_layout_target",
                    doc! {"layoutVersion":1,"targetUserId":1},
                    false,
                ),
                (
                    "admin_affinity_graph_edge_layout_component_lod",
                    doc! {"layoutVersion":1,"componentId":1,"lodLevel":1},
                    false,
                ),
                (
                    "admin_affinity_graph_edge_layout_weight",
                    doc! {"layoutVersion":1,"weight":-1},
                    false,
                ),
                (
                    "admin_affinity_graph_edge_layout",
                    doc! {"layoutVersion":1},
                    false,
                ),
            ]
            .map(|(name, keys, unique)| {
                IndexModel::builder()
                    .keys(keys)
                    .options(
                        IndexOptions::builder()
                            .name(name.to_owned())
                            .unique(unique)
                            .build(),
                    )
                    .build()
            }),
        )
        .await?;
    db.collection::<Document>("adminAffinityGraphForests")
        .create_indexes(
            [
                (
                    "admin_affinity_graph_forest_layout_component",
                    doc! {"layoutVersion":1,"componentId":1},
                    true,
                ),
                (
                    "admin_affinity_graph_forest_layout_size",
                    doc! {"layoutVersion":1,"memberCount":-1},
                    false,
                ),
                (
                    "admin_affinity_graph_forest_layout",
                    doc! {"layoutVersion":1},
                    false,
                ),
            ]
            .map(|(name, keys, unique)| {
                IndexModel::builder()
                    .keys(keys)
                    .options(
                        IndexOptions::builder()
                            .name(name.to_owned())
                            .unique(unique)
                            .build(),
                    )
                    .build()
            }),
        )
        .await?;
    db.collection::<Document>("adminAffinityGraphLayouts")
        .create_indexes(
            [
                (
                    "admin_affinity_graph_layout_version",
                    doc! {"layoutVersion":1},
                    true,
                ),
                (
                    "admin_affinity_graph_layout_generated_at",
                    doc! {"generatedAtIso":1},
                    false,
                ),
            ]
            .map(|(name, keys, unique)| {
                IndexModel::builder()
                    .keys(keys)
                    .options(
                        IndexOptions::builder()
                            .name(name.to_owned())
                            .unique(unique)
                            .build(),
                    )
                    .build()
            }),
        )
        .await?;
    db.collection::<Document>("adminAffinityGraphNodes")
        .create_indexes(
            [
                (
                    "admin_affinity_graph_node_layout_user",
                    doc! {"layoutVersion":1,"userId":1},
                    true,
                ),
                (
                    "admin_affinity_graph_node_layout_tile",
                    doc! {"layoutVersion":1,"tileZ":1,"tileX":1,"tileY":1},
                    false,
                ),
                (
                    "admin_affinity_graph_node_layout_position",
                    doc! {"layoutVersion":1,"x":1,"z":1},
                    false,
                ),
                (
                    "admin_affinity_graph_node_layout_component",
                    doc! {"layoutVersion":1,"componentId":1},
                    false,
                ),
                (
                    "admin_affinity_graph_node_layout_centrality",
                    doc! {"layoutVersion":1,"centrality":-1},
                    false,
                ),
                (
                    "admin_affinity_graph_node_layout",
                    doc! {"layoutVersion":1},
                    false,
                ),
            ]
            .map(|(name, keys, unique)| {
                IndexModel::builder()
                    .keys(keys)
                    .options(
                        IndexOptions::builder()
                            .name(name.to_owned())
                            .unique(unique)
                            .build(),
                    )
                    .build()
            }),
        )
        .await?;
    Ok(())
}

pub async fn rebuild(db: &Database, group: Option<&str>) -> Result<GraphMeta> {
    let mut g = load(db, group, &GraphQuery::default(), true).await?;
    let layout = g.components();
    let version = &g.meta.layout_version;
    let mut positions = vec![Position::default(); g.nodes.len()];
    let mut parts = vec![0usize; g.nodes.len()];
    let mut forests = Vec::with_capacity(layout.parts.len());
    let mut nodes = Vec::with_capacity(g.nodes.len().min(1000));
    for (i, c) in layout.parts.iter().enumerate() {
        let part = component_id(i);
        let origin = center(i);
        let mut forest = bson::to_document(&g.forest(i, c))?;
        forest.insert("layoutVersion", version);
        forests.push(forest);
        for (j, &id) in c.nodes.iter().enumerate() {
            let p = origin.point(&g.nodes[id].id, j, c.nodes.len());
            positions[id] = p;
            parts[id] = i;
            let n = g.positioned(&layout, id, &part, p);
            let (tx, ty) = Position {
                x: round(p.x),
                y: round(p.y),
                z: round(p.z),
            }
            .tile(MAX_ZOOM);
            let mut row = bson::to_document(&n)?;
            row.remove("id");
            row.insert("userId", n.id);
            row.insert("layoutVersion", version);
            row.insert("tileZ", MAX_ZOOM);
            row.insert("tileX", tx);
            row.insert("tileY", ty);
            nodes.push(row);
            if nodes.len() == 1000 {
                db.collection::<Document>(NODES)
                    .insert_many(nodes.drain(..))
                    .await?;
            }
        }
    }
    if !nodes.is_empty() {
        db.collection::<Document>(NODES).insert_many(nodes).await?;
    }
    for batch in g.edges.chunks(1000) {
        let edges=batch.iter().map(|e|{
let source=g.by_id[&e.source];let target=g.by_id[&e.target];
let a=positions[source];let b=positions[target];
let(ax,ay)=a.tile(MAX_ZOOM);let(bx,by)=b.tile(MAX_ZOOM);
let lod=if e.weight>=0.8{0}else if e.weight>=0.5{1}else{2};
doc!{"layoutVersion":version,"sourceUserId":&e.source,"targetUserId":&e.target,"weight":e.weight,"affinityScore":e.affinity_score,"componentId":component_id(parts[source]),"lodLevel":lod,"tileZ":MAX_ZOOM,
"minTileX":ax.min(bx),"maxTileX":ax.max(bx),"minTileY":ay.min(by),"maxTileY":ay.max(by),
"minX":round(a.x.min(b.x)),"minY":round(a.y.min(b.y)),"minZ":round(a.z.min(b.z)),
"maxX":round(a.x.max(b.x)),"maxY":round(a.y.max(b.y)),"maxZ":round(a.z.max(b.z)),"updatedDate":&e.updated_date}
});
        db.collection::<Document>(EDGES).insert_many(edges).await?;
    }
    if !forests.is_empty() {
        db.collection::<Document>(FORESTS)
            .insert_many(forests)
            .await?;
    }
    // Readers only discover versions whose nodes, edges and forests have been saved.
    let mut meta = bson::to_document(&g.meta)?;
    meta.remove("materialized");
    meta.insert("scopeKey", scope(group));
    db.collection::<Document>(LAYOUTS).insert_one(meta).await?;
    Ok(g.meta)
}

async fn stored_layout(
    db: &Database,
    group: Option<&str>,
    version: &str,
) -> Result<Option<GraphMeta>> {
    let mut filter = doc! {"scopeKey":scope(group)};
    if !version.is_empty() {
        filter.insert("layoutVersion", version);
    }
    let Some(mut row) = db
        .collection::<Document>(LAYOUTS)
        .find_one(filter)
        .sort(doc! {"generatedAtIso":-1})
        .await?
    else {
        return Ok(None);
    };
    if text(&row, "layoutVersion").is_empty() {
        return Ok(None);
    }
    for (k, v) in [
        ("maxZoom", MAX_ZOOM),
        ("tileSize", 256),
        ("nodeRenderBudget", NODE_BUDGET),
        ("edgeRenderBudget", EDGE_BUDGET),
    ] {
        if matches!(row.get(k), None | Some(bson::Bson::Null)) {
            row.insert(k, v);
        }
    }
    let mut meta: GraphMeta = bson::from_document(row)?;
    meta.materialized = true;
    if meta.source.trim().is_empty() {
        meta.source = "materialized".into()
    }
    if meta.generated_at_iso.trim().is_empty() {
        meta.generated_at_iso = iso(OffsetDateTime::now_utc())
    }
    Ok(Some(meta))
}

async fn stored_forests(db: &Database, m: &GraphMeta, q: &GraphQuery) -> Result<GraphForests> {
    let mut page = q.page(m.component_count, m);
    // Component IDs encode descending size rank. Keep the Java page boundary on non-aligned offsets.
    let first = page.offset / page.limit * page.limit;
    let ids: Vec<_> = (first..first.saturating_add(page.limit).min(page.forest_count))
        .map(|i| component_id(i as usize))
        .collect();
    if !ids.is_empty() {
        let mut cur = db
            .collection::<GraphForest>(FORESTS)
            .find(doc! {"layoutVersion":&m.layout_version,"componentId":{"$in":&ids}})
            .await?;
        let mut rows = HashMap::with_capacity(ids.len());
        while let Some(row) = cur.try_next().await? {
            rows.insert(row.component_id.clone(), row);
        }
        page.forests = ids.iter().filter_map(|id| rows.remove(id)).collect();
    }
    Ok(page)
}
async fn stored_tile(db: &Database, m: GraphMeta, q: &GraphQuery) -> Result<GraphTile> {
    let (z, x, y) = q.tile(m.max_zoom);
    let span = WORLD_RADIUS * 2. / f64::from(1 << z);
    let bounds = |i: i32| {
        let low = f64::from(i) * span - WORLD_RADIUS;
        doc! {"$gte":low,"$lte":low+span}
    };
    let mut filter = doc! {"layoutVersion":&m.layout_version,"x":bounds(x),"z":bounds(y)};
    let part = q.component_id.trim();
    if !part.is_empty() {
        filter.insert("componentId", part);
    }
    let node_limit = m.node_render_budget.max(0);
    let edge_limit = m.edge_render_budget.max(0);
    let mut out = GraphTile {
        generated_at_iso: m.generated_at_iso,
        source: m.source,
        layout_version: m.layout_version,
        z,
        x,
        y,
        ..Default::default()
    };
    let nodes = db.collection::<GraphNode>(NODES);
    let mut cur = nodes
        .find(filter.clone())
        .sort(doc! {"centrality":-1,"userId":1})
        .limit(i64::from(node_limit) + 1)
        .await?;
    while let Some(mut n) = cur.try_next().await? {
        if out.node_count >= node_limit {
            out.node_count = nodes.count_documents(filter).await? as i32;
            out.truncated = true;
            break;
        }
        if n.name.trim().is_empty() {
            n.name = if n.initials.trim().is_empty() {
                n.id.clone()
            } else {
                n.initials.clone()
            };
        }
        if n.initials.trim().is_empty() {
            n.initials = initials(&n.name);
        }
        n.images = trimmed_strings(n.images.iter().map(String::as_str));
        n.image.get_or_insert_default();
        out.nodes.push(n);
        out.node_count += 1;
    }
    if out.nodes.is_empty() {
        return Ok(out);
    }
    let ids: Vec<_> = out.nodes.iter().map(|n| n.id.as_str()).collect();
    let (lo, hi) = q.weight_range();
    let mut edges = doc! {"layoutVersion":&out.layout_version,"sourceUserId":{"$in":&ids},"targetUserId":{"$in":ids},"weight":{"$gte":lo,"$lte":hi}};
    if !part.is_empty() {
        edges.insert("componentId", part);
    }
    let mut cur = db
        .collection::<Document>(EDGES)
        .find(edges)
        .sort(doc! {"weight":-1,"sourceUserId":1,"targetUserId":1})
        .limit(i64::from(edge_limit) + 1)
        .projection(
            doc! {"sourceUserId":1,"targetUserId":1,"weight":1,"affinityScore":1,"updatedDate":1},
        )
        .await?;
    while let Some(row) = cur.try_next().await? {
        if out.edge_count >= edge_limit {
            out.truncated = true;
            break;
        }
        let a = text(&row, "sourceUserId");
        let b = text(&row, "targetUserId");
        let weight = number(&row, "weight", 0.);
        out.edges.push(GraphEdge {
            id: edge_id(&row, a, b),
            source: a.into(),
            target: b.into(),
            weight,
            affinity_score: number(&row, "affinityScore", weight),
            updated_date: text(&row, "updatedDate").into(),
        });
        out.edge_count += 1;
    }
    Ok(out)
}
pub async fn query(
    db: &Database,
    group: Option<&str>,
    view: &str,
    q: &GraphQuery,
) -> Result<Value> {
    if view == "rebuild" {
        return Ok(json!(rebuild(db, group).await?));
    }
    if view == "tiles" || matches!(view, "meta" | "forests") && q.weight_range() == (0., 1.) {
        let version = if view == "tiles" {
            q.layout_version.trim()
        } else {
            ""
        };
        if let Some(meta) = stored_layout(db, group, version).await? {
            return Ok(match view {
                "forests" => json!(stored_forests(db, &meta, q).await?),
                "tiles" => json!(stored_tile(db, meta, q).await?),
                _ => json!(meta),
            });
        }
    }
    live(db, group, view, q).await
}
