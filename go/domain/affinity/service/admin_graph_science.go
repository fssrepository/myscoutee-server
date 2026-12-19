package service

import (
	"cmp"
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"math"
	"slices"
	"strconv"
	"strings"
	"time"
)

type GraphScience struct {
	Health                                 int64
	Label, Insight                         string
	Metrics, Bridges, Communities, Signals map[string]int64
	Daily                                  map[string]map[string]int64
}
type link struct {
	left, right     int
	weight          float64
	evidence        int
	weak, recurring bool
	first, last     string
}
type genderScore struct {
	sum float64
	n   int
}
type network struct {
	users     *profiles.ProfileStatistics
	nodes     map[string]int
	ids       []string
	links     []link
	positions map[[2]int]int
	ratings   map[string]genderScore
}

func (g *network) user(id string) int {
	if id == "" || g.users.Names[id] == "" {
		return -1
	}
	if i, ok := g.nodes[id]; ok {
		return i
	}
	i := len(g.ids)
	g.ids = append(g.ids, id)
	g.nodes[id] = i
	return i
}
func (g *network) add(a, b string, weight float64, n int, weak, recurring bool, stamp string) {
	if a == "" || b == "" || a == b {
		return
	}
	left, right := g.user(a), g.user(b)
	// Keep valid nodes even when their only neighbour is outside the workspace.
	if left < 0 || right < 0 {
		return
	}
	if a > b {
		left, right = right, left
	}
	pair := [2]int{left, right}
	i, ok := g.positions[pair]
	if !ok {
		i = len(g.links)
		g.positions[pair] = i
		g.links = append(g.links, link{left: left, right: right})
	}
	l := &g.links[i]
	l.weight = max(l.weight, weight)
	l.evidence += max(1, n)
	l.weak = l.weak || weak
	l.recurring = l.recurring || recurring || l.evidence > 2
	if stamp != "" {
		if l.first == "" || stamp < l.first {
			l.first = stamp
		}
		l.last = max(l.last, stamp)
	}
}
func (g *network) affinity(row bson.M) {
	e := object(row["evidence"])
	count := func(k string) int { return int(number(e[k], 0)) }
	out, in := count("pairOutsideNetworkCount"), count("pairInsideNetworkCount")
	mutual, met := count("mutualSingleCount"), count("metCount")
	n := out + in + mutual + met + count("singleOneSidedCount")
	w := min(1.4, max(0.05, number(row["edgeWeight"], 0)))
	g.add(field(row, "leftUserId"), field(row, "rightUserId"), w, n, out > 0 || w < 0.35, mutual+met+in > 1 || n > 2, field(row, "updatedDate"))
}
func (g *network) rating(from, to string, v float64) {
	a, b := g.users.GraphGenders[from], g.users.GraphGenders[to]
	if a == "" || b == "" || v <= 0 {
		return
	}
	k := a + "-to-" + b + "-avg-tenths"
	entry := g.ratings[k]
	entry.sum += v
	entry.n++
	g.ratings[k] = entry
}
func (g *network) rate(row bson.M) {
	a, b, c := field(row, "ownerUserId"), field(row, "relatedUserId"), field(row, "secondaryRelatedUserId")
	g.rating(a, b, number(row["scoreGiven"], 0))
	g.rating(b, a, number(row["scoreReceived"], 0))
	context := strings.ToLower(field(row, "socialContext"))
	mutual := row["mutuallyRated"] == true
	met := row["met"] == true || context == "met"
	base := 0.35
	switch {
	case mutual:
		base = 0.9
	case met:
		base = 0.7
	case context == "inside-network":
		base = 0.55
	case context == "outside-network":
		base = 0.25
	}
	w := max(base, min(1, number(row["affinityScore"], 0)/10))
	weak, recurring := context == "outside-network" || !mutual && !met && w < 0.45, mutual || met || number(row["bridgeCount"], 0) > 1
	stamp := cmp.Or(field(row, "updatedDate"), field(row, "createdDate"))
	g.add(a, b, w, 1, weak, recurring, stamp)
	if c != "" {
		g.add(b, c, max(0.18, w*0.75), 1, weak, recurring, stamp)
		if context == "inside-network" {
			g.add(a, c, max(0.16, w*0.45), 1, true, false, stamp)
		}
	}
	if bridge := field(row, "bridgeUserId"); bridge != "" && bridge != a && bridge != b {
		g.add(bridge, b, max(0.12, w*0.35), 1, true, false, stamp)
	}
}

type graphMember struct {
	id, stamp string
	instant   *time.Time
}

func (g *network) load(ctx context.Context, db *mongo.Database) error {
	type event struct{ members []graphMember }
	var events []event
	index := map[string]int{}
	member := func(row bson.M) {
		uid, action, met := field(row, "userId"), field(row, "actionAtIso"), field(row, "metAtIso")
		g.add(field(row, "invitedByUserId"), uid, 0.38, 1, true, false, cmp.Or(action, met, field(row, "updatedDate")))
		if uid == "" || !strings.EqualFold(field(row, "status"), "accepted") {
			return
		}
		id := field(row, "ownerId")
		i, ok := index[id]
		if !ok {
			i = len(events)
			index[id] = i
			events = append(events, event{})
		}
		if len(events[i].members) < 60 {
			stamp := cmp.Or(met, action)
			events[i].members = append(events[i].members, graphMember{uid, stamp, util.ParseInstant(stamp)})
		}
	}
	for _, src := range []struct {
		name, fields string
		filter       bson.M
		read         func(bson.M)
	}{
		{"userAffinityEdges", "leftUserId rightUserId evidence edgeWeight updatedDate", bson.M{}, g.affinity},
		{"userRates", "ownerUserId relatedUserId secondaryRelatedUserId socialContext mutuallyRated met affinityScore bridgeCount bridgeUserId updatedDate createdDate scoreGiven scoreReceived", bson.M{}, g.rate},
		{"activityMembers", "ownerId userId invitedByUserId actionAtIso metAtIso updatedDate status", bson.M{"ownerType": "event"}, member},
	} {
		projection := bson.M{"_id": 0}
		for _, f := range strings.Fields(src.fields) {
			projection[f] = 1
		}
		cur, err := db.Collection(src.name).Find(ctx, src.filter, options.Find().SetProjection(projection))
		if err != nil {
			return err
		}
		defer cur.Close(ctx)
		for cur.Next(ctx) {
			var row bson.M
			if err := cur.Decode(&row); err != nil {
				return err
			}
			src.read(row)
		}
		if err := cur.Err(); err != nil {
			return err
		}
	}
	for _, e := range events {
		for i, a := range e.members {
			for _, b := range e.members[i+1:] {
				stamp := b.stamp
				if a.instant != nil && (b.instant == nil || a.instant.After(*b.instant)) {
					stamp = a.stamp
				}
				g.add(a.id, b.id, 0.22, 1, true, false, stamp)
			}
		}
	}
	return nil
}

// Preserve the first-seen order of edges and neighbours for the eight label propagation passes.
type graphNeighbor struct {
	id     int
	weight float64
}
type adjacency struct {
	order     []int
	neighbors [][]graphNeighbor
}

func (g *network) adjacency() adjacency {
	a := adjacency{neighbors: make([][]graphNeighbor, len(g.ids))}
	add := func(from, to int, w float64) {
		if len(a.neighbors[from]) == 0 {
			a.order = append(a.order, from)
		}
		a.neighbors[from] = append(a.neighbors[from], graphNeighbor{to, w})
	}
	for _, e := range g.links {
		add(e.left, e.right, e.weight)
		add(e.right, e.left, e.weight)
	}
	return a
}
func (g *network) communities(a adjacency) []int {
	labels := make([]int, len(g.ids))
	for _, id := range a.order {
		labels[id] = id
	}
	scores := map[int]float64{}
	for range 8 {
		changed := false
		for _, id := range a.order {
			clear(scores)
			for _, n := range a.neighbors[id] {
				scores[labels[n.id]] += max(.01, n.weight)
			}
			best, top := labels[id], float64(-1)
			for label, score := range scores {
				if score > top || score == top && g.ids[label] < g.ids[best] {
					best = label
					top = score
				}
			}
			if labels[id] != best {
				labels[id] = best
				changed = true
			}
		}
		if !changed {
			break
		}
	}
	return labels
}

func (g *network) structure(a adjacency, labels []int) (map[string]int64, int64, int64) {
	bridges := map[string]int64{}
	communities := map[int]bool{}
	marks := make([]int, len(g.ids))
	visited := make([]int, len(g.ids))
	var total, reach float64
	limit := min(250, len(a.order))
	for i, id := range a.order {
		neighbors := a.neighbors[id]
		if i >= limit && len(neighbors) < 2 {
			continue
		}
		clear(communities)
		var weight float64
		for _, n := range neighbors {
			communities[labels[n.id]] = true
			weight += n.weight
			marks[n.id] = i + 1
		}
		// Count links between neighbours while marking nodes reached within two hops.
		linked, seen := 0, 0
		visited[id] = i + 1
		for _, n := range neighbors {
			if i < limit && visited[n.id] != i+1 {
				visited[n.id] = i + 1
				seen++
			}
			for _, other := range a.neighbors[n.id] {
				if marks[other.id] == i+1 {
					linked++
				}
				if i < limit && visited[other.id] != i+1 {
					visited[other.id] = i + 1
					seen++
				}
			}
		}
		if i < limit {
			reach += float64(seen) / float64(max(1, len(a.order)-1))
		}
		degree := len(neighbors)
		clustering := float64(linked) / float64(max(1, degree*(degree-1)))
		total += clustering
		if len(communities) > 1 {
			score := float64((len(communities)-1)*34+degree*4) + weight*10 - clustering*22
			bridges[g.users.Names[g.ids[id]]] = max(1, int64(math.Round(score)))
		}
	}
	if len(bridges) > 8 {
		keys := make([]string, 0, len(bridges))
		for k := range bridges {
			keys = append(keys, k)
		}
		slices.SortFunc(keys, func(a, b string) int { return cmp.Or(cmp.Compare(bridges[b], bridges[a]), cmp.Compare(a, b)) })
		for _, k := range keys[8:] {
			delete(bridges, k)
		}
	}
	return bridges, int64(math.Round(total / float64(max(1, len(a.order))) * 100)), int64(math.Round(reach / float64(max(1, limit)) * 100))
}

func graphPct(n, total int64) int64 { return min(100, (n*100+total/2)/max(1, total)) }
func graphInsight(nodes, reach, weak, clustering, bridges int64) string {
	switch {
	case nodes < 8:
		return "stats.graph.insight.cold"
	case reach < 45:
		return "stats.graph.insight.fragmented"
	case weak < 20:
		return "stats.graph.insight.closed"
	case clustering > 68:
		return "stats.graph.insight.cliques"
	case bridges < max(2, nodes/18):
		return "stats.graph.insight.bridge-risk"
	default:
		return "stats.graph.insight.healthy"
	}
}
func (g *network) activity(today time.Time, existing map[string]map[string]int64, bridges, communities, quality int64) map[string]map[string]int64 {
	out := make(map[string]map[string]int64, 14)
	type dayStats struct {
		active, newCount, recurring, weak int64
		weight                            float64
		key                               string
	}
	var days [14]dayStats
	today = today.UTC().Truncate(24 * time.Hour)
	for i := range days {
		key := today.AddDate(0, 0, -i).Format(time.DateOnly)
		if old, ok := existing[key]; i != 0 && ok {
			out[key] = old
			continue
		}
		days[i].key = key
	}
	for _, e := range g.links {
		if t := util.ParseInstant(e.first); t != nil {
			i := int(today.Sub(t.UTC().Truncate(24*time.Hour)) / (24 * time.Hour))
			if i >= 0 && i < 14 {
				days[i].newCount++
			}
		}
		if t := util.ParseInstant(e.last); t != nil {
			i := int(today.Sub(t.UTC().Truncate(24*time.Hour)) / (24 * time.Hour))
			if e.recurring && i >= 0 && i < 14 {
				days[i].recurring++
			}
			for j := max(0, i-30); j <= min(13, i); j++ {
				d := &days[j]
				if d.key == "" {
					continue
				}
				d.active++
				d.weight += min(1, e.weight)
				if e.weak {
					d.weak++
				}
			}
		}
	}
	for _, d := range days {
		if d.key != "" {
			out[d.key] = map[string]int64{"activeEdges": d.active, "newEdges": d.newCount, "recurringEdges": d.recurring, "weakTies": d.weak, "bridgeUsers": bridges, "communities": communities, "networkQuality": int64(math.Round(d.weight / float64(max(1, d.active)) * 100)), "clusterQuality": quality}
		}
	}
	return out
}

func RefreshGraph(ctx context.Context, db *mongo.Database, p *profiles.ProfileStatistics, existing map[string]map[string]int64, now time.Time, communityLabel string) (GraphScience, error) {
	g := network{users: p, nodes: map[string]int{}, positions: map[[2]int]int{}, ratings: map[string]genderScore{}}
	if len(p.Names) != 0 {
		if err := g.load(ctx, db); err != nil {
			return GraphScience{}, err
		}
	}
	a := g.adjacency()
	labels := g.communities(a)
	sizes := map[int]int64{}
	for _, i := range a.order {
		sizes[labels[i]]++
	}
	counts := make([]int64, 0, len(sizes))
	for _, n := range sizes {
		counts = append(counts, n)
	}
	slices.Sort(counts)
	communities := map[string]int64{}
	var largest int64
	for i, n := range counts {
		communities[communityLabel+" "+strconv.Itoa(len(counts)-i)] = n
		largest = max(largest, n)
	}
	bridges, clustering, reach := g.structure(a, labels)
	nodes, edges := int64(len(g.ids)), int64(len(g.links))
	var weakCount, recurringCount int64
	var weight float64
	for _, e := range g.links {
		if e.weak {
			weakCount++
		}
		if e.recurring {
			recurringCount++
		}
		weight += min(1, e.weight)
	}
	weak, recurring := graphPct(weakCount, edges), graphPct(recurringCount, edges)
	largestPct := graphPct(largest, nodes)
	networkQuality := int64(math.Round(weight / float64(max(1, edges)) * 100))
	clusterBalance := max(0, 100-math.Abs(float64(clustering)-38)*2.2)
	var clusterQuality int64
	if nodes > 1 {
		largestBalance := max(0, 100-float64(max(0, largestPct-40))*1.7)
		coverage := min(100, float64(len(sizes))*100/max(1, float64(nodes)/7))
		clusterQuality = int64(math.Round(clusterBalance*0.45 + largestBalance*0.35 + coverage*0.20))
	}
	weakHealth := max(0, 100-math.Abs(float64(weak)-35)*2.1)
	health := max(20, min(100, int64(math.Round(float64(reach)*.36+weakHealth*.24+clusterBalance*.22+min(100, float64(recurring)*2.2)*.18))))
	label := "stats.graph.health.risk"
	if health >= 80 {
		label = "stats.graph.health.good"
	} else if health >= 60 {
		label = "stats.graph.health.watch"
	}
	numBridges, numCommunities := int64(len(bridges)), int64(len(communities))
	metrics := map[string]int64{
		"users": nodes, "edges": edges, "communities": numCommunities, "bridge-users": numBridges,
		"avg-degree-tenths": (edges*20 + nodes/2) / max(1, nodes), "reachability-2-hop": reach, "clustering": clustering,
		"weak-tie-ratio": weak, "recurring-edge-ratio": recurring, "network-quality": networkQuality, "cluster-quality": clusterQuality}
	for _, k := range []string{"female-to-male-avg-tenths", "male-to-female-avg-tenths", "female-to-female-avg-tenths", "male-to-male-avg-tenths"} {
		v := g.ratings[k]
		metrics[k] = int64(math.Round(v.sum * 10 / float64(max(1, v.n))))
	}
	signals := map[string]int64{"reachability-2-hop": reach, "weak-tie-ratio": weak, "clustering": clustering, "recurring-edge-ratio": recurring, "bridge-coverage": graphPct(numBridges, nodes), "largest-community": largestPct, "network-quality": networkQuality, "cluster-quality": clusterQuality}
	return GraphScience{Health: health, Label: label, Insight: graphInsight(nodes, reach, weak, clustering, numBridges), Metrics: metrics, Bridges: bridges, Communities: communities, Signals: signals, Daily: g.activity(now, existing, numBridges, numCommunities, clusterQuality)}, nil
}
