package gen

import (
	"cmp"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm"
	"math/rand/v2"
	"slices"
	"strings"
)

type MingleRequest struct {
	Graph            algorithm.StableGroupPlanner
	Members          []string
	GroupSize, Round int
	TableNumbers     []int
	Previous         [][]string
	Genders          map[string]string
	Balance, Random  bool
}

type MingleTable struct {
	Number  int      `json:"tableNumber" bson:"tableNumber"`
	Members []string `json:"memberUserIds" bson:"memberUserIds"`
}

func rotateSelection(ids []string, n, round int) []string {
	if n == 0 {
		return nil
	}
	if n >= len(ids) {
		return ids
	}
	start := ((round - 1) * n) % len(ids)
	return append(slices.Clone(ids[start:min(len(ids), start+n)]), ids[:max(0, start+n-len(ids))]...)
}

// Java allocates the extra seat in an odd-sized table to the first available category.
func balancedMembers(ids []string, genders map[string]string, size, round, limit int) ([]string, []map[string]int) {
	byKind := map[string][]string{}
	var kinds []string
	for _, id := range ids {
		k := genders[id]
		if k == "" {
			continue
		}
		if len(byKind[k]) == 0 {
			kinds = append(kinds, k)
		}
		byKind[k] = append(byKind[k], id)
	}
	if len(kinds) != 2 {
		return nil, nil
	}
	slices.SortFunc(kinds, algorithm.CompareIDs)
	a, b := byKind[kinds[0]], byKind[kinds[1]]
	half := size / 2
	tables := min((len(a)+len(b))/size, len(a)/half, len(b)/half, limit)
	seats := tables * half
	extra := min(tables*(size%2), len(a)-seats)
	selected := slices.Clone(rotateSelection(a, seats+extra, round))
	selected = append(selected, rotateSelection(b, tables*size-seats-extra, round)...)
	slices.SortFunc(selected, algorithm.CompareIDs)
	quotas := make([]map[string]int, tables)
	for i := range quotas {
		first := half
		if i < extra {
			first++
		}
		quotas[i] = map[string]int{kinds[0]: first, kinds[1]: size - first}
	}
	return selected, quotas
}

func (q MingleRequest) Generate() []MingleTable {
	members := util.DistinctIDs(q.Members)
	slices.SortFunc(members, algorithm.CompareIDs)
	size, round := min(20, max(2, q.GroupSize)), max(1, q.Round)
	var numbers []int
	for _, n := range q.TableNumbers {
		if n > 0 && !slices.Contains(numbers, n) {
			numbers = append(numbers, n)
		}
	}
	genders := map[string]string{}
	for uid, g := range q.Genders {
		genders[strings.TrimSpace(uid)] = strings.ToLower(strings.TrimSpace(g))
	}
	var quotas []map[string]int
	if q.Balance {
		limit := len(members)
		if len(q.TableNumbers) > 0 {
			limit = len(numbers)
		}
		members, quotas = balancedMembers(members, genders, size, round, limit)
	}
	count := (len(members) + size - 1) / size
	if len(numbers) == 0 {
		for i := range count {
			numbers = append(numbers, i+1)
		}
	} else {
		numbers = numbers[:min(count, len(numbers))]
	}
	if !q.Balance && len(members) > size*len(numbers) {
		members = rotateSelection(members, size*len(numbers), round)
		slices.SortFunc(members, algorithm.CompareIDs)
	}
	tables := make([]MingleTable, len(numbers))
	for i, n := range numbers {
		tables[i].Number = n
	}
	repeats := map[string]map[string]int{}
	total := map[string]int{}
	for _, history := range q.Previous {
		ids := util.DistinctIDs(history)
		for _, left := range ids {
			if repeats[left] == nil {
				repeats[left] = map[string]int{}
			}
			for _, right := range ids {
				if left != right {
					repeats[left][right]++
					total[left]++
				}
			}
		}
	}
	if q.Random {
		rand.Shuffle(len(members), func(i, j int) { members[i], members[j] = members[j], members[i] })
	}
	slices.SortStableFunc(members, func(a, b string) int { return cmp.Compare(total[b], total[a]) })
	for _, uid := range members {
		best := -1
		var bestRepeats, bestGap, bestSize int
		var bestAffinity float64
		for i, t := range tables {
			if len(t.Members) >= size {
				continue
			}
			cost, same, gap := 0, 0, 0
			for _, other := range t.Members {
				cost += repeats[uid][other]
				if genders[other] == genders[uid] {
					same++
				}
			}
			if q.Balance {
				if same >= quotas[i][genders[uid]] {
					continue
				}
				gap = 2*(same+1) - len(t.Members) - 1
				gap = max(gap, -gap)
			}
			var weight float64
			if !q.Random {
				weight = q.Graph.GroupWeight(uid, t.Members)
			}
			if best < 0 || cmp.Or(cmp.Compare(cost, bestRepeats), cmp.Compare(gap, bestGap), cmp.Compare(bestAffinity, weight), cmp.Compare(len(t.Members), bestSize)) < 0 {
				best, bestRepeats, bestGap, bestAffinity, bestSize = i, cost, gap, weight, len(t.Members)
			}
		}
		if best < 0 {
			return nil
		}
		tables[best].Members = append(tables[best].Members, uid)
	}
	single, donor := -1, -1
	for i, t := range tables {
		if single < 0 && len(t.Members) == 1 {
			single = i
		}
		if len(t.Members) > 2 && (donor < 0 || len(t.Members) > len(tables[donor].Members)) {
			donor = i
		}
	}
	if single >= 0 && donor >= 0 {
		ids := tables[donor].Members
		tables[single].Members = append(tables[single].Members, ids[len(ids)-1])
		tables[donor].Members = ids[:len(ids)-1]
	}
	for _, t := range tables {
		slices.SortFunc(t.Members, algorithm.CompareIDs)
	}
	return slices.DeleteFunc(tables, func(t MingleTable) bool { return len(t.Members) == 0 })
}
