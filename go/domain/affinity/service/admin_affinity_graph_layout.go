package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/affinity/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"strings"
	"time"
)

const (
	layoutCollection = "adminAffinityGraphLayouts"
	nodeCollection   = "adminAffinityGraphNodes"
	edgeCollection   = "adminAffinityGraphEdges"
	forestCollection = "adminAffinityGraphForests"
)

func EnsureGraphIndexes(ctx context.Context, db *mongo.Database) error {
	if _, err := db.Collection("adminAffinityGraphEdges").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}, {Key: "sourceUserId", Value: 1}, {Key: "targetUserId", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_edge_layout_pair").SetUnique(true)},
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}, {Key: "sourceUserId", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_edge_layout_source")},
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}, {Key: "targetUserId", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_edge_layout_target")},
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}, {Key: "componentId", Value: 1}, {Key: "lodLevel", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_edge_layout_component_lod")},
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}, {Key: "weight", Value: -1}}, Options: options.Index().SetName("admin_affinity_graph_edge_layout_weight")},
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_edge_layout")},
	}); err != nil {
		return err
	}
	if _, err := db.Collection("adminAffinityGraphForests").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}, {Key: "componentId", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_forest_layout_component").SetUnique(true)},
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}, {Key: "memberCount", Value: -1}}, Options: options.Index().SetName("admin_affinity_graph_forest_layout_size")},
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_forest_layout")},
	}); err != nil {
		return err
	}
	if _, err := db.Collection("adminAffinityGraphLayouts").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_layout_version").SetUnique(true)},
		{Keys: bson.D{{Key: "generatedAtIso", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_layout_generated_at")},
	}); err != nil {
		return err
	}
	if _, err := db.Collection("adminAffinityGraphNodes").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}, {Key: "userId", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_node_layout_user").SetUnique(true)},
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}, {Key: "tileZ", Value: 1}, {Key: "tileX", Value: 1}, {Key: "tileY", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_node_layout_tile")},
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}, {Key: "x", Value: 1}, {Key: "z", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_node_layout_position")},
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}, {Key: "componentId", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_node_layout_component")},
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}, {Key: "centrality", Value: -1}}, Options: options.Index().SetName("admin_affinity_graph_node_layout_centrality")},
		{Keys: bson.D{{Key: "layoutVersion", Value: 1}}, Options: options.Index().SetName("admin_affinity_graph_node_layout")},
	}); err != nil {
		return err
	}
	return nil
}

type graphLayoutRecord struct {
	dto.GraphMeta `bson:",inline"`
	Scope         string `bson:"scopeKey"`
}
type graphNodeRecord struct {
	dto.GraphNode `bson:",inline"`
	Layout        string `bson:"layoutVersion"`
	TileZ         int    `bson:"tileZ"`
	TileX         int    `bson:"tileX"`
	TileY         int    `bson:"tileY"`
}
type graphForestRecord struct {
	dto.GraphForest `bson:",inline"`
	Layout          string `bson:"layoutVersion"`
}

func RebuildGraph(ctx context.Context, db *mongo.Database, group *string) (dto.GraphMeta, error) {
	g, err := loadGraph(ctx, db, group, GraphQuery{}, true)
	if err != nil {
		return dto.GraphMeta{}, err
	}
	layout := g.components()
	version := g.meta.LayoutVersion
	positions := make([]position, len(g.nodes))
	parts := make([]string, len(g.nodes))
	forests := make([]graphForestRecord, 0, len(layout.parts))
	nodes := make([]graphNodeRecord, 0, len(g.nodes))
	for i, c := range layout.parts {
		part, origin := componentID(i), center(i)
		forests = append(forests, graphForestRecord{g.forest(i, c), version})
		for j, id := range c.nodes {
			p := origin.point(g.nodes[id].ID, j, len(c.nodes))
			positions[id] = p
			parts[id] = part
			n := layout.positioned(&g, id, part, p)
			tx, ty := (position{*n.X, *n.Y, *n.Z}).tile(maxZoom)
			nodes = append(nodes, graphNodeRecord{n, version, maxZoom, tx, ty})
		}
	}
	if len(nodes) > 0 {
		if _, err := db.Collection(nodeCollection).InsertMany(ctx, nodes); err != nil {
			return dto.GraphMeta{}, err
		}
	}
	// Limit intermediate BSON, particularly on dense graphs.
	for batch := range slices.Chunk(g.edges, 1000) {
		edges := make([]bson.M, 0, len(batch))
		for _, e := range batch {
			source, target := g.byID[e.Source], g.byID[e.Target]
			a, b := positions[source], positions[target]
			ax, ay := a.tile(maxZoom)
			bx, by := b.tile(maxZoom)
			lod := 2
			if e.Weight >= .8 {
				lod = 0
			} else if e.Weight >= .5 {
				lod = 1
			}
			edges = append(edges, bson.M{"layoutVersion": version, "sourceUserId": e.Source, "targetUserId": e.Target, "weight": e.Weight, "affinityScore": e.AffinityScore, "componentId": parts[source], "lodLevel": lod, "tileZ": maxZoom,
				"minTileX": min(ax, bx), "maxTileX": max(ax, bx), "minTileY": min(ay, by), "maxTileY": max(ay, by),
				"minX": graphRound(min(a.x, b.x)), "minY": graphRound(min(a.y, b.y)), "minZ": graphRound(min(a.z, b.z)),
				"maxX": graphRound(max(a.x, b.x)), "maxY": graphRound(max(a.y, b.y)), "maxZ": graphRound(max(a.z, b.z)), "updatedDate": e.UpdatedDate})
		}
		if _, err := db.Collection(edgeCollection).InsertMany(ctx, edges); err != nil {
			return dto.GraphMeta{}, err
		}
	}
	if len(forests) > 0 {
		if _, err := db.Collection(forestCollection).InsertMany(ctx, forests); err != nil {
			return dto.GraphMeta{}, err
		}
	}
	// Readers only discover versions whose nodes, edges and forests have been saved.
	_, err = db.Collection(layoutCollection).InsertOne(ctx, graphLayoutRecord{g.meta, graphScope(group)})
	return g.meta, err
}

func storedLayout(ctx context.Context, db *mongo.Database, group *string, version string) (*dto.GraphMeta, error) {
	filter := bson.M{"scopeKey": graphScope(group)}
	opts := options.FindOne()
	if version != "" {
		filter["layoutVersion"] = version
	} else {
		opts.SetSort(bson.D{{Key: "generatedAtIso", Value: -1}})
	}
	m := dto.GraphMeta{MaxZoom: maxZoom, TileSize: 256, NodeRenderBudget: nodeBudget, EdgeRenderBudget: edgeBudget, Materialized: true}
	err := db.Collection(layoutCollection).FindOne(ctx, filter, opts).Decode(&m)
	if err == mongo.ErrNoDocuments {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if strings.TrimSpace(m.LayoutVersion) == "" {
		return nil, nil
	}
	m.Source = cmp.Or(strings.TrimSpace(m.Source), "materialized")
	if strings.TrimSpace(m.GeneratedAtIso) == "" {
		m.GeneratedAtIso = util.ISO(time.Now())
	}
	return &m, nil
}

func storedForests(ctx context.Context, db *mongo.Database, m dto.GraphMeta, q GraphQuery) (dto.GraphForests, error) {
	p := q.page(m.ComponentCount, m)
	// Component IDs encode descending size rank. Keep the Java page boundary on non-aligned offsets.
	first := p.Offset / p.Limit * p.Limit
	ids := make([]string, 0, min(p.Limit, max(0, p.ForestCount-first)))
	for i := first; i < min(p.ForestCount, first+p.Limit); i++ {
		ids = append(ids, componentID(i))
	}
	if len(ids) == 0 {
		return p, nil
	}
	rows, err := store.Find[dto.GraphForest](ctx, db.Collection(forestCollection), bson.M{"layoutVersion": m.LayoutVersion, "componentId": bson.M{"$in": ids}})
	if err != nil {
		return p, err
	}
	byID := make(map[string]int, len(rows))
	for i, r := range rows {
		byID[r.ComponentID] = i
	}
	for _, id := range ids {
		if i, ok := byID[id]; ok {
			p.Forests = append(p.Forests, rows[i])
		}
	}
	return p, nil
}

func storedTile(ctx context.Context, db *mongo.Database, m dto.GraphMeta, q GraphQuery) (dto.GraphTile, error) {
	z, x, y := q.tile(min(30, max(0, m.MaxZoom)))
	span := worldRadius * 2 / float64(int(1)<<z)
	bounds := func(i int) bson.M {
		low := float64(i)*span - worldRadius
		return bson.M{"$gte": low, "$lte": low + span}
	}
	filter := bson.M{"layoutVersion": m.LayoutVersion, "x": bounds(x), "z": bounds(y)}
	if q.ComponentID != "" {
		filter["componentId"] = q.ComponentID
	}
	nodeLimit, edgeLimit := max(0, m.NodeRenderBudget), max(0, m.EdgeRenderBudget)
	out := dto.GraphTile{GeneratedAtIso: m.GeneratedAtIso, Source: m.Source, LayoutVersion: m.LayoutVersion, Z: z, X: x, Y: y, Nodes: []dto.GraphNode{}, Edges: []dto.GraphEdge{}}
	nodes := db.Collection(nodeCollection)
	rows, err := store.Find[dto.GraphNode](ctx, nodes, filter, options.Find().SetSort(bson.D{{Key: "centrality", Value: -1}, {Key: "userId", Value: 1}}).SetLimit(int64(nodeLimit)+1))
	if err != nil {
		return out, err
	}
	out.NodeCount = len(rows)
	if len(rows) > nodeLimit {
		n, err := nodes.CountDocuments(ctx, filter)
		if err != nil {
			return out, err
		}
		out.Truncated = true
		out.NodeCount = int(n)
		rows = rows[:nodeLimit]
	}
	if len(rows) == 0 {
		return out, nil
	}
	ids := make([]string, 0, len(rows))
	for i := range rows {
		n := &rows[i]
		n.Name = util.FirstNonBlank(n.Name, n.Initials, n.ID)
		n.Initials = cmp.Or(strings.TrimSpace(n.Initials), graphInitials(n.Name))
		n.Images = util.TrimmedStrings(n.Images)
		if n.Image == nil {
			n.Image = new(string)
		}
		ids = append(ids, n.ID)
	}
	out.Nodes = rows
	lo, hi := q.weightRange()
	edgeFilter := bson.M{"layoutVersion": m.LayoutVersion, "sourceUserId": bson.M{"$in": ids}, "targetUserId": bson.M{"$in": ids}, "weight": bson.M{"$gte": lo, "$lte": hi}}
	if q.ComponentID != "" {
		edgeFilter["componentId"] = q.ComponentID
	}
	cur, err := db.Collection(edgeCollection).Find(ctx, edgeFilter, options.Find().SetSort(bson.D{{Key: "weight", Value: -1}, {Key: "sourceUserId", Value: 1}, {Key: "targetUserId", Value: 1}}).SetLimit(int64(edgeLimit)+1).SetProjection(bson.M{"sourceUserId": 1, "targetUserId": 1, "weight": 1, "affinityScore": 1, "updatedDate": 1}))
	if err != nil {
		return out, err
	}
	defer cur.Close(ctx)
	for cur.Next(ctx) {
		if len(out.Edges) >= edgeLimit {
			out.Truncated = true
			break
		}
		var e dto.GraphEdge
		if err := cur.Decode(&e); err != nil {
			return out, err
		}
		out.Edges = append(out.Edges, e)
	}
	out.EdgeCount = len(out.Edges)
	return out, cur.Err()
}

func QueryGraph(ctx context.Context, db *mongo.Database, group *string, view string, q GraphQuery) (any, error) {
	if view == "rebuild" {
		return RebuildGraph(ctx, db, group)
	}
	q.LayoutVersion = strings.TrimSpace(q.LayoutVersion)
	q.ComponentID = strings.TrimSpace(q.ComponentID)
	lo, hi := q.weightRange()
	if view == "tiles" || (view == "meta" || view == "forests") && lo == 0 && hi == 1 {
		version := ""
		if view == "tiles" {
			version = q.LayoutVersion
		}
		meta, err := storedLayout(ctx, db, group, version)
		if err != nil {
			return nil, err
		}
		if meta != nil {
			switch view {
			case "meta":
				return meta, nil
			case "forests":
				return storedForests(ctx, db, *meta, q)
			case "tiles":
				return storedTile(ctx, db, *meta, q)
			}
		}
	}
	return LiveGraph(ctx, db, group, view, q)
}
