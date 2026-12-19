package algorithm

import (
	"cmp"
	"slices"
	"unicode/utf16"

	"github.com/fssrepository/myscoutee-server/go/domain/affinity/api"
)

// StableGroupPlanner keeps the strongest observation for each undirected pair.
type StableGroupPlanner map[string]map[string]float64

func NewPlanner(snapshot *api.GraphSnapshot) StableGroupPlanner {
	p := StableGroupPlanner{}
	for _, id := range snapshot.Users {
		p[id] = map[string]float64{}
	}
	for _, edge := range snapshot.Edges {
		a, b := edge.Left, edge.Right
		if a == b || a == "" || b == "" || edge.Weight <= 0 {
			continue
		}
		if p[a] == nil {
			p[a] = map[string]float64{}
		}
		if p[b] == nil {
			p[b] = map[string]float64{}
		}
		weight := max(p[a][b], edge.Weight)
		p[a][b], p[b][a] = weight, weight
	}
	return p
}

func CompareIDs(a, b string) int {
	return slices.Compare(utf16.Encode([]rune(a)), utf16.Encode([]rune(b)))
}

type inviteScore struct {
	anchor, selected, degree float64
}

// The priority job allows partial batches and has no type quotas.
func (p StableGroupPlanner) PlanInviteBatch(candidates, locked []string, limit int) []string {
	anchors, pool := map[string]int{}, map[string]int{}
	for i, id := range locked {
		if p[id] != nil {
			anchors[id] = i + 1
		}
	}
	for i, id := range candidates {
		if p[id] != nil && anchors[id] == 0 {
			pool[id] = i + 1
		}
	}
	scores := map[string]*inviteScore{}
	for id := range pool {
		score := &inviteScore{}
		neighbors := make([]string, 0, len(p[id]))
		for other := range p[id] {
			if anchors[other] > 0 || pool[other] > 0 {
				neighbors = append(neighbors, other)
			}
		}
		// Keep the addition order stable even when the map seed changes.
		position := func(id string) int {
			if n := anchors[id]; n > 0 {
				return n
			}
			return len(locked) + pool[id]
		}
		slices.SortFunc(neighbors, func(a, b string) int { return cmp.Compare(position(a), position(b)) })
		for _, other := range neighbors {
			if anchors[other] > 0 {
				score.anchor += p[id][other]
			} else {
				score.degree += p[id][other]
			}
		}
		scores[id] = score
	}
	result := []string{}
	for len(result) < limit && len(scores) > 0 {
		best, highest := "", 0.0
		for id, s := range scores {
			if len(result) == 0 && len(anchors) == 0 {
				if s.degree <= 0 {
					continue
				}
			} else if s.anchor <= 0 && s.selected <= 0 {
				continue
			}
			score := s.anchor*100 + s.selected*10 + s.degree
			if best == "" || score > highest || score == highest && CompareIDs(id, best) < 0 {
				best, highest = id, score
			}
		}
		if best == "" {
			break
		}
		result = append(result, best)
		delete(scores, best)
		for other, w := range p[best] {
			if s := scores[other]; s != nil {
				s.selected += w
			}
		}
	}
	return result
}

// GroupRange describes one explicitly configured room.
type GroupRange struct{ Min, Max int }
type component struct {
	ids    []string
	weight float64
}

func (p StableGroupPlanner) components(pool []string) []component {
	available := map[string]bool{}
	for _, id := range pool {
		available[id] = true
	}
	var result []component
	for _, root := range pool {
		if !available[root] {
			continue
		}
		delete(available, root)
		ids := []string{root}
		for i := 0; i < len(ids); i++ {
			for other := range p[ids[i]] {
				if available[other] {
					delete(available, other)
					ids = append(ids, other)
				}
			}
		}
		if len(ids) < 2 {
			continue
		}
		slices.SortFunc(ids, CompareIDs)
		weight := 0.0
		inside := map[string]bool{}
		for _, id := range ids {
			inside[id] = true
		}
		for _, id := range ids {
			delete(inside, id)
			edges := []string{}
			for other := range p[id] {
				if inside[other] {
					edges = append(edges, other)
				}
			}
			slices.SortFunc(edges, CompareIDs)
			for _, other := range edges {
				weight += p[id][other]
			}
		}
		result = append(result, component{ids, weight})
	}
	slices.SortFunc(result, func(a, b component) int {
		if n := cmp.Compare(len(a.ids), len(b.ids)); n != 0 {
			return n
		}
		if n := cmp.Compare(b.weight, a.weight); n != 0 {
			return n
		}
		return CompareIDs(a.ids[0], b.ids[0])
	})
	return result
}

func (p StableGroupPlanner) targetRooms(pool []string, ranges []GroupRange, minimum int) ([][]string, bool) {
	if len(ranges) == 0 {
		return [][]string{}, true
	}
	r := ranges[0]
	lower := max(2, r.Min)
	remaining := minimum - lower
	for _, c := range p.components(pool) {
		limit := min(r.Max, len(c.ids), len(pool)-remaining)
		if limit < lower {
			continue
		}
		// With no type quotas the selection for a smaller room is a prefix of this batch.
		selected := p.PlanInviteBatch(c.ids, nil, limit)
		for size := len(selected); size >= lower; size-- {
			used := map[string]bool{}
			for _, id := range selected[:size] {
				used[id] = true
			}
			rest := make([]string, 0, len(pool)-size)
			for _, id := range pool {
				if !used[id] {
					rest = append(rest, id)
				}
			}
			if tail, ok := p.targetRooms(rest, ranges[1:], remaining); ok {
				return append([][]string{slices.Clone(selected[:size])}, tail...), true
			}
		}
	}
	return nil, false
}

func (p StableGroupPlanner) GroupWeight(id string, group []string) float64 {
	total := 0.0
	for _, other := range group {
		if id != other {
			total += p[id][other]
		}
	}
	return total
}

func (p StableGroupPlanner) swapPair(left, right []string, kinds map[string]string) bool {
	best, i, j := 0.0, -1, -1
	for a, x := range left {
		for b, y := range right {
			if kinds[x] != kinds[y] {
				continue
			}
			gainA := p.GroupWeight(y, left) - p[x][y] - p.GroupWeight(x, left)
			gainB := p.GroupWeight(x, right) - p[y][x] - p.GroupWeight(y, right)
			if gainA+gainB > best {
				best, i, j = gainA+gainB, a, b
			}
		}
	}
	if i < 0 {
		return false
	}
	left[i], right[j] = right[j], left[i]
	return true
}

// PlanGroups uses the longest feasible prefix of the requested room sizes.
// It returns only connected groups before the scheduler applies its coverage rule.
func (p StableGroupPlanner) PlanGroups(users []string, ranges []GroupRange, kinds map[string]string) [][]string {
	pool := []string{}
	seen := map[string]bool{}
	for _, id := range users {
		if p[id] != nil && !seen[id] {
			seen[id] = true
			pool = append(pool, id)
		}
	}
	slices.SortFunc(pool, CompareIDs)
	minimum := 0
	for _, r := range ranges {
		minimum += max(2, r.Min)
	}
	var groups [][]string
	for n := len(ranges); n > 0; n-- {
		if len(pool) >= minimum {
			if plan, ok := p.targetRooms(pool, ranges[:n], minimum); ok {
				groups = plan
				break
			}
		}
		minimum -= max(2, ranges[n-1].Min)
	}
	for pass := 0; pass < 5; pass++ {
		changed := false
		for i, left := range groups {
			for _, right := range groups[i+1:] {
				if p.swapPair(left, right, kinds) {
					changed = true
				}
			}
		}
		if !changed {
			break
		}
	}
	for _, group := range groups {
		slices.SortFunc(group, CompareIDs)
	}
	return groups
}
