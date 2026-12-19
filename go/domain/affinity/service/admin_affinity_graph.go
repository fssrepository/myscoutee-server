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
	"math"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf16"
)

const maxZoom = 6
const nodeBudget = 1000
const edgeBudget = 5000
const worldRadius = 620.

type GraphQuery struct {
	MinWeight, MaxWeight                *float64
	Depth, ForestLevel, Offset, Z, X, Y int
	Limit                               *int
	LayoutVersion, ComponentID, UserID  string
}

func (q GraphQuery) weightRange() (float64, float64) {
	lo, hi := 0., 1.
	if f := q.MinWeight; f != nil && !math.IsNaN(*f) && !math.IsInf(*f, 0) {
		lo = max(0, min(1, *f))
	}
	if f := q.MaxWeight; f != nil && !math.IsNaN(*f) && !math.IsInf(*f, 0) {
		hi = max(0, min(1, *f))
	}
	return min(lo, hi), max(lo, hi)
}
func (q GraphQuery) tile(zoom int) (int, int, int) {
	z := max(0, min(zoom, q.Z))
	last := 1<<z - 1
	return z, max(0, min(last, q.X)), max(0, min(last, q.Y))
}
func (q GraphQuery) page(total int, m dto.GraphMeta) dto.GraphForests {
	levels := 0
	for 16<<levels < total {
		levels++
	}
	level := max(0, min(levels, q.ForestLevel))
	limit := 16 << level
	if q.Limit != nil {
		limit = *q.Limit
	}
	return dto.GraphForests{GeneratedAtIso: m.GeneratedAtIso, Source: m.Source, LayoutVersion: m.LayoutVersion, ForestCount: total, ForestLevel: level, MaxForestLevel: levels, Limit: max(1, min(total, limit)), Offset: max(0, min(total, q.Offset)), Forests: []dto.GraphForest{}}
}
func graphScope(group *string) string {
	if group == nil {
		return "dating"
	}
	return *group
}
func graphInitials(s string) string {
	r := []rune{}
	for _, word := range strings.Fields(s) {
		for _, c := range word {
			r = append(r, c)
			break
		}
		if len(r) == 3 {
			break
		}
	}
	return strings.ToUpper(string(r))
}
func nodeOrder(a, b dto.GraphNode) int {
	return cmp.Or(cmp.Compare(a.Name, b.Name), cmp.Compare(a.ID, b.ID))
}
func edgeOrder(a, b dto.GraphEdge) int {
	return cmp.Or(cmp.Compare(a.Source, b.Source), cmp.Compare(a.Target, b.Target))
}

type graphSnapshot struct {
	meta  dto.GraphMeta
	nodes []dto.GraphNode
	edges []dto.GraphEdge
	byID  map[string]int
}

func loadGraph(ctx context.Context, db *mongo.Database, group *string, q GraphQuery, rebuild bool) (graphSnapshot, error) {
	now := time.Now().UTC()
	stamp := util.ISO(now)
	scope := graphScope(group)
	g := graphSnapshot{nodes: []dto.GraphNode{}, edges: []dto.GraphEdge{}, byID: map[string]int{}, meta: dto.GraphMeta{GeneratedAtIso: stamp, Source: "http", LayoutVersion: "live-" + scope + "-" + stamp, MaxZoom: maxZoom, TileSize: 256, NodeRenderBudget: nodeBudget, EdgeRenderBudget: edgeBudget}}
	if rebuild {
		g.meta.LayoutVersion = "layout-" + scope + "-" + strconv.FormatInt(now.UnixMilli(), 10)
		g.meta.Source = "materialized"
		g.meta.Materialized = true
	}
	cur, err := db.Collection("users").Find(ctx, bson.M{"workspaceGroupId": group}, options.Find().SetProjection(bson.M{"_id": 0, "userId": 1, "name": 1, "initials": 1, "gender": 1, "city": 1, "age": 1, "headline": 1, "traitLabel": 1, "statusText": 1, "profileStatus": 1, "images": 1}))
	if err != nil {
		return g, err
	}
	defer cur.Close(ctx)
	for cur.Next(ctx) {
		var node dto.GraphNode
		if err := cur.Decode(&node); err != nil {
			return g, err
		}
		node.ID = strings.TrimSpace(node.ID)
		if node.ID == "" || strings.HasPrefix(node.ID, "admin-demo-") {
			continue
		}
		node.ProfileStatus = strings.TrimSpace(node.ProfileStatus)
		switch strings.ToLower(node.ProfileStatus) {
		case "public", "friends only", "host only":
		default:
			continue
		}
		node.Name = util.FirstNonBlank(node.Name, node.Initials, node.ID)
		initials := []rune(strings.TrimSpace(node.Initials))
		if len(initials) == 0 {
			node.Initials = graphInitials(node.Name)
		} else {
			node.Initials = strings.ToUpper(string(initials[:min(3, len(initials))]))
		}
		node.Gender = strings.TrimSpace(node.Gender)
		node.City = strings.TrimSpace(node.City)
		node.Headline = strings.TrimSpace(node.Headline)
		node.TraitLabel = strings.TrimSpace(node.TraitLabel)
		node.StatusText = strings.TrimSpace(node.StatusText)
		node.Images = util.TrimmedStrings(node.Images)
		if len(node.Images) > 0 {
			node.Image = &node.Images[0]
		} else {
			node.Images = []string{}
		}
		if i, ok := g.byID[node.ID]; ok {
			g.nodes[i] = node
		} else {
			g.byID[node.ID] = len(g.nodes)
			g.nodes = append(g.nodes, node)
		}
	}
	if err := cur.Err(); err != nil {
		return g, err
	}
	g.meta.MemberCount = len(g.nodes)
	if len(g.nodes) < 2 {
		return g, nil
	}
	edges, err := db.Collection("userAffinityEdges").Find(ctx, bson.M{}, options.Find().SetProjection(bson.M{"leftUserId": 1, "rightUserId": 1, "edgeWeight": 1, "affinityScore": 1, "updatedDate": 1}))
	if err != nil {
		return g, err
	}
	defer edges.Close(ctx)
	pairs := map[[2]string]dto.GraphEdge{}
	for edges.Next(ctx) {
		var row struct {
			ID       store.MongoID `bson:"_id"`
			Left     string        `bson:"leftUserId"`
			Right    string        `bson:"rightUserId"`
			Weight   *float64      `bson:"edgeWeight"`
			Affinity *float64      `bson:"affinityScore"`
			Updated  string        `bson:"updatedDate"`
		}
		if err := edges.Decode(&row); err != nil {
			return g, err
		}
		a, b := strings.TrimSpace(row.Left), strings.TrimSpace(row.Right)
		_, left := g.byID[a]
		_, right := g.byID[b]
		if a == b || !left || !right {
			continue
		}
		finite := func(v *float64) bool { return v != nil && !math.IsNaN(*v) && !math.IsInf(*v, 0) }
		weight := 0.
		if finite(row.Weight) {
			weight = *row.Weight
		} else if finite(row.Affinity) {
			weight = *row.Affinity
		}
		weight = min(1., weight)
		pair := [2]string{min(a, b), max(a, b)}
		if weight <= pairs[pair].Weight {
			continue
		}
		score := weight
		if finite(row.Affinity) {
			score = *row.Affinity
		}
		pairs[pair] = dto.GraphEdge{ID: cmp.Or(string(row.ID), pair[0]+":"+pair[1]), Source: a, Target: b, Weight: weight, AffinityScore: score, UpdatedDate: strings.TrimSpace(row.Updated)}
	}
	if err := edges.Err(); err != nil {
		return g, err
	}
	lo, hi := q.weightRange()
	for _, edge := range pairs {
		if edge.Weight >= lo && edge.Weight <= hi {
			g.edges = append(g.edges, edge)
		}
	}
	slices.SortFunc(g.edges, edgeOrder)
	g.meta.LinkCount = len(g.edges)
	return g, nil
}
func (g *graphSnapshot) neighborhood(q GraphQuery) dto.GraphNeighborhood {
	depth := max(1, min(3, q.Depth))
	id := strings.TrimSpace(q.UserID)
	n := dto.GraphNeighborhood{GeneratedAtIso: g.meta.GeneratedAtIso, Source: g.meta.Source, LayoutVersion: g.meta.LayoutVersion, CenterUserID: id, Depth: depth, Nodes: []dto.GraphNode{}, Edges: []dto.GraphEdge{}}
	root, ok := g.byID[id]
	if !ok {
		return n
	}
	adj := make([][]int, len(g.nodes))
	for _, e := range g.edges {
		a, b := g.byID[e.Source], g.byID[e.Target]
		adj[a] = append(adj[a], b)
		adj[b] = append(adj[b], a)
	}
	seen := make([]bool, len(adj))
	seen[root] = true
	queue := []int{root}
	for i, start := 0, 0; i < depth && start < len(queue); i++ {
		end := len(queue)
		for _, a := range queue[start:end] {
			for _, b := range adj[a] {
				if !seen[b] {
					seen[b] = true
					queue = append(queue, b)
				}
			}
		}
		start = end
	}
	for _, i := range queue {
		n.Nodes = append(n.Nodes, g.nodes[i])
	}
	slices.SortFunc(n.Nodes, nodeOrder)
	for _, e := range g.edges {
		if seen[g.byID[e.Source]] && seen[g.byID[e.Target]] {
			n.Edges = append(n.Edges, e)
		}
	}
	return n
}
func graphRound(v float64) float64 { return math.Floor(v*1000+.5) / 1000 }

type position struct{ x, y, z float64 }

func center(i int) position {
	angle, d := float64(i)*2.399963229728653, 0.
	if i != 0 {
		d = 70 + math.Sqrt(float64(i))*42
	}
	return position{math.Cos(angle) * d, float64(i%3-1) * 10, math.Sin(angle) * d}
}
func (p position) point(id string, i, n int) position {
	if n <= 1 {
		return p
	}
	hash := uint32(2166136261)
	for _, c := range utf16.Encode([]rune(id)) {
		hash = (hash ^ uint32(c)) * 16777619
	}
	r := max(7, math.Sqrt(float64(n))*4.6)
	y := 1 - float64(i)/float64(n-1)*2
	shell := math.Sqrt(max(0, 1-y*y))
	theta := math.Pi*(3-math.Sqrt(5))*float64(i) + float64(hash%1000)/1000*.45
	return position{p.x + math.Cos(theta)*shell*r, p.y + y*r, p.z + math.Sin(theta)*shell*r}
}
func (p position) tile(z int) (int, int) {
	axis := func(v float64) int {
		return int(max(0, min(.999999, (v+worldRadius)/(worldRadius*2))) * float64(int(1)<<z))
	}
	return axis(p.x), axis(p.z)
}

type component struct {
	nodes                 []int
	representative, links int
	weight                float64
}
type graphLayout struct {
	parts    []component
	degrees  []int
	weighted []float64
	highest  float64
}

func (g *graphSnapshot) components() graphLayout {
	n := len(g.nodes)
	l := graphLayout{degrees: make([]int, n), weighted: make([]float64, n)}
	parent := make([]int, n)
	for i := range parent {
		parent[i] = i
	}
	root := func(i int) int {
		for parent[i] != i {
			parent[i] = parent[parent[i]]
			i = parent[i]
		}
		return i
	}
	for _, e := range g.edges {
		a, b := g.byID[e.Source], g.byID[e.Target]
		parent[root(b)] = root(a)
		for _, i := range []int{a, b} {
			l.degrees[i]++
			l.weighted[i] += e.Weight
			l.highest = max(l.highest, l.weighted[i])
		}
	}
	index := map[int]int{}
	for i := range g.nodes {
		id := root(i)
		j, ok := index[id]
		if !ok {
			j = len(l.parts)
			index[id] = j
			l.parts = append(l.parts, component{representative: i})
		}
		part := &l.parts[j]
		part.nodes = append(part.nodes, i)
		k := part.representative
		if l.degrees[i] > l.degrees[k] || l.degrees[i] == l.degrees[k] && (l.weighted[i] > l.weighted[k] || l.weighted[i] == l.weighted[k] && nodeOrder(g.nodes[i], g.nodes[k]) < 0) {
			part.representative = i
		}
	}
	for _, e := range g.edges {
		part := &l.parts[index[root(g.byID[e.Source])]]
		part.links++
		part.weight += e.Weight
	}
	slices.SortFunc(l.parts, func(a, b component) int {
		return cmp.Or(cmp.Compare(len(b.nodes), len(a.nodes)), cmp.Compare(g.nodes[a.nodes[0]].ID, g.nodes[b.nodes[0]].ID))
	})
	g.meta.ComponentCount = len(l.parts)
	for _, p := range l.parts {
		if len(p.nodes) == 1 && p.links == 0 {
			g.meta.IsolatedCount++
		}
	}
	return l
}
func componentID(i int) string { return "c" + strconv.Itoa(i) }
func (g *graphSnapshot) forest(i int, c component) dto.GraphForest {
	n := g.nodes[c.representative]
	p := center(i)
	return dto.GraphForest{ComponentID: componentID(i), RepresentativeUserID: n.ID, RepresentativeName: n.Name, RepresentativeInitials: n.Initials, Gender: n.Gender, MemberCount: len(c.nodes), EdgeCount: c.links, WeightedDegree: graphRound(c.weight), X: graphRound(p.x), Y: graphRound(p.y), Z: graphRound(p.z), Radius: graphRound(max(3, math.Sqrt(float64(len(c.nodes)))*5.5))}
}
func (l *graphLayout) positioned(g *graphSnapshot, i int, part string, p position) dto.GraphNode {
	n := g.nodes[i]
	n.ComponentID = &part
	x, y, z := graphRound(p.x), graphRound(p.y), graphRound(p.z)
	n.X = &x
	n.Y = &y
	n.Z = &z
	n.Degree = &l.degrees[i]
	weight, centrality := graphRound(l.weighted[i]), 0.
	if l.highest > 0 {
		centrality = graphRound(l.weighted[i] / l.highest)
	}
	n.WeightedDegree = &weight
	n.Centrality = &centrality
	return n
}
func (g *graphSnapshot) tile(q GraphQuery, l graphLayout) dto.GraphTile {
	z, x, y := q.tile(maxZoom)
	out := dto.GraphTile{GeneratedAtIso: g.meta.GeneratedAtIso, Source: "http", LayoutVersion: cmp.Or(q.LayoutVersion, g.meta.LayoutVersion), Z: z, X: x, Y: y, Nodes: []dto.GraphNode{}, Edges: []dto.GraphEdge{}}
	visible := map[string]bool{}
	for i, c := range l.parts {
		part := componentID(i)
		if q.ComponentID != "" && q.ComponentID != part {
			continue
		}
		origin := center(i)
		for j, id := range c.nodes {
			n := g.nodes[id]
			p := origin.point(n.ID, j, len(c.nodes))
			tx, ty := p.tile(z)
			if tx != x || ty != y {
				continue
			}
			out.NodeCount++
			if out.NodeCount <= nodeBudget {
				out.Nodes = append(out.Nodes, l.positioned(g, id, part, p))
				visible[n.ID] = true
			} else {
				out.Truncated = true
			}
		}
	}
	for _, e := range g.edges {
		if !visible[e.Source] || !visible[e.Target] {
			continue
		}
		if len(out.Edges) == edgeBudget {
			out.Truncated = true
			break
		}
		out.Edges = append(out.Edges, e)
	}
	out.EdgeCount = len(out.Edges)
	return out
}
func LiveGraph(ctx context.Context, db *mongo.Database, group *string, view string, q GraphQuery) (any, error) {
	q.LayoutVersion = strings.TrimSpace(q.LayoutVersion)
	q.ComponentID = strings.TrimSpace(q.ComponentID)
	g, err := loadGraph(ctx, db, group, q, false)
	if err != nil {
		return nil, err
	}
	switch view {
	case "full":
		slices.SortFunc(g.nodes, nodeOrder)
		return dto.Graph{GeneratedAtIso: g.meta.GeneratedAtIso, Source: g.meta.Source, LayoutVersion: g.meta.LayoutVersion, Nodes: g.nodes, Edges: g.edges}, nil
	case "neighborhood":
		return g.neighborhood(q), nil
	}
	layout := g.components()
	switch view {
	case "tiles":
		return g.tile(q, layout), nil
	case "forests":
		p := q.page(len(layout.parts), g.meta)
		for i := p.Offset; i < min(len(layout.parts), p.Offset+p.Limit); i++ {
			p.Forests = append(p.Forests, g.forest(i, layout.parts[i]))
		}
		return p, nil
	}
	return g.meta, nil
}
