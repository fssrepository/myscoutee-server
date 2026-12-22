package gen

import (
	"slices"
	"testing"

	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/api"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm"
)

func TestRandomRoomsRespectAffinityAndCapacity(t *testing.T) {
	planner := algorithm.NewPlanner(&affinity.GraphSnapshot{
		Users: []string{"a", "b", "c", "d", "isolated"},
		Edges: []affinity.Edge{
			{Left: "a", Right: "b", Weight: 1}, {Left: "b", Right: "c", Weight: 0.1}, {Left: "c", Right: "d", Weight: 0.9},
		},
	})
	for _, tc := range []struct {
		name          string
		users, locked []string
		want          [][]string
	}{
		{"below minimum", []string{"a"}, nil, nil},
		{"disconnected users", []string{"a", "isolated"}, nil, nil},
		{"one complete room", []string{"a", "b", "isolated"}, nil, [][]string{{"a", "b"}}},
		{"stronger ties first", []string{"d", "a", "b", "c", "a"}, nil, [][]string{{"a", "b"}, {"c", "d"}}},
		{"fill anchored room", []string{"a", "b", "c", "d"}, []string{"c", "absent"}, [][]string{{"c", "d"}, {"a", "b"}}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			pair := algorithm.GroupRange{Min: 2, Max: 2}
			targets := []GroupTarget{{GroupID: "one", Range: pair, Locked: tc.locked}, {GroupID: "two", Range: pair}}
			plans, ok := GenerateTargets(planner, tc.users, targets, nil, false)
			if !ok || len(plans) != len(tc.want) {
				t.Fatalf("plans = %+v, ok = %v, want %v", plans, ok, tc.want)
			}
			for i, plan := range plans {
				if plan.Target.GroupID != targets[i].GroupID || !slices.Equal(plan.Members, tc.want[i]) {
					t.Errorf("plan %d = %+v, want %v", i, plan, tc.want[i])
				}
			}
		})
	}
}
