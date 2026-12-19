package gen

import (
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm"
	"slices"
)

type GroupTarget struct {
	GroupID, OwnerID string
	Range            algorithm.GroupRange
	Locked           []string
	Ordinal          int
}
type GroupPlan struct {
	Target  GroupTarget
	Members []string
}

func fallbackGroups(users []string, ranges []algorithm.GroupRange) [][]string {
	sorted := slices.Clone(users)
	slices.SortFunc(sorted, algorithm.CompareIDs)
	minimum, maximum, n := 0, 0, 0
	for _, r := range ranges {
		if minimum+r.Min > len(users) {
			break
		}
		minimum += r.Min
		maximum += r.Max
		n++
	}
	remaining := sorted[:min(len(sorted), maximum)]
	result := make([][]string, 0, n)
	for _, r := range ranges[:n] {
		minimum -= r.Min
		size := min(r.Max, max(r.Min, len(remaining)-minimum))
		if size > len(remaining) {
			break
		}
		result = append(result, remaining[:size:size])
		remaining = remaining[size:]
	}
	return result
}

// GenerateTargets preserves existing assignments first. For tournament starts,
// verify full coverage before the scheduler changes any room membership.
func GenerateTargets(p algorithm.StableGroupPlanner, users []string, targets []GroupTarget, kinds map[string]string, exact bool) ([]GroupPlan, bool) {
	pool := map[string]bool{}
	remaining := []string{}
	for _, id := range users {
		if p[id] != nil && !pool[id] {
			pool[id] = true
			remaining = append(remaining, id)
		}
	}
	if len(targets) == 0 || len(pool) == 0 && !exact {
		return nil, true
	}
	anchored := map[string]bool{}
	for i, t := range targets {
		var ids []string
		for _, id := range t.Locked {
			if pool[id] && !anchored[id] {
				anchored[id] = true
				ids = append(ids, id)
			}
		}
		targets[i].Locked = ids
	}
	remaining = slices.DeleteFunc(remaining, func(id string) bool { return anchored[id] })
	assigned := map[string][]string{}
	empty := []GroupTarget{}
	ranges := []algorithm.GroupRange{}
	plans := []GroupPlan{}
	for _, t := range targets {
		count := len(t.Locked)
		if count > t.Range.Max {
			continue
		}
		if count == 0 {
			empty = append(empty, t)
			ranges = append(ranges, t.Range)
			continue
		}
		lower, upper := max(0, t.Range.Min-count), t.Range.Max-count
		var fill []string
		if upper > 0 {
			fill = p.PlanInviteBatch(remaining, t.Locked, upper)
		}
		if len(fill) < lower && exact {
			fill = slices.Clone(remaining)
			slices.SortFunc(fill, algorithm.CompareIDs)
			fill = fill[:min(upper, len(fill))]
		}
		if len(fill) < lower {
			continue
		}
		used := map[string]bool{}
		for _, id := range fill {
			used[id] = true
		}
		remaining = slices.DeleteFunc(remaining, func(id string) bool { return used[id] })
		ids := append(slices.Clone(t.Locked), fill...)
		assigned[t.GroupID] = ids
		plans = append(plans, GroupPlan{t, ids})
	}
	if len(empty) > 0 {
		groups := p.PlanGroups(remaining, ranges, kinds)
		if exact && len(groups) != len(empty) {
			groups = fallbackGroups(remaining, ranges)
		}
		for i, ids := range groups {
			assigned[empty[i].GroupID] = ids
			plans = append(plans, GroupPlan{empty[i], ids})
		}
	}
	if !exact {
		return plans, true
	}
	plans = plans[:0]
	seen := map[string]bool{}
	for _, t := range targets {
		ids := assigned[t.GroupID]
		if seen[t.GroupID] || len(ids) > 0 && (len(ids) < t.Range.Min || len(ids) > t.Range.Max) {
			return nil, false
		}
		seen[t.GroupID] = true
		for _, id := range ids {
			if !pool[id] {
				return nil, false
			}
			delete(pool, id)
		}
		plans = append(plans, GroupPlan{t, ids})
	}
	if len(pool) != 0 {
		return nil, false
	}
	return plans, true
}
