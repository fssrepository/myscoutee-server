package gen

import (
	"cmp"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"slices"
	"strings"
)

func Placeholder(group, id string) bool {
	suffix, ok := strings.CutPrefix(id, group+"-member-")
	if !ok || suffix == "" {
		return false
	}
	for _, ch := range suffix {
		if ch < '0' || ch > '9' {
			return false
		}
	}
	return true
}

func RecordMatch(row *dto.EventLeaderboardFifaStandingRow, scored, conceded int32) {
	row.Played++
	row.GoalsFor += scored
	row.GoalsAgainst += conceded
	row.GoalDiff = row.GoalsFor - row.GoalsAgainst
	switch {
	case scored > conceded:
		row.Wins++
		row.Points += 3
	case scored == conceded:
		row.Draws++
		row.Points++
	default:
		row.Losses++
	}
}

func CompareScore(a, b dto.EventLeaderboardScoreStandingRow) int {
	if a.Total != b.Total {
		return cmp.Compare(b.Total, a.Total)
	}
	return algorithm.CompareIDs(a.MemberName, b.MemberName)
}

func CompareFifa(a, b dto.EventLeaderboardFifaStandingRow) int {
	if a.Points != b.Points {
		return cmp.Compare(b.Points, a.Points)
	}
	if a.GoalDiff != b.GoalDiff {
		return cmp.Compare(b.GoalDiff, a.GoalDiff)
	}
	if a.GoalsFor != b.GoalsFor {
		return cmp.Compare(b.GoalsFor, a.GoalsFor)
	}
	return algorithm.CompareIDs(a.MemberName, b.MemberName)
}

// Generate ranks the assigned members and open seats before the display adds former players.
func Generate(group *dto.EventLeaderboardGroup, members []dto.EventLeaderboardMember, mode string) {
	group.ScoreRows = []dto.EventLeaderboardScoreStandingRow{}
	group.FifaRows = []dto.EventLeaderboardFifaStandingRow{}
	group.AdvancingMemberIDs = []string{}
	advance := func(id string) {
		if len(group.AdvancingMemberIDs) < int(group.AdvancePerGroup) && strings.TrimSpace(id) != "" && (group.GroupID == "" || !Placeholder(group.GroupID, id)) {
			group.AdvancingMemberIDs = append(group.AdvancingMemberIDs, id)
		}
	}
	if strings.EqualFold(mode, "Fifa") {
		byID := map[string]dto.EventLeaderboardFifaStandingRow{}
		for _, m := range members {
			byID[m.MemberID] = dto.EventLeaderboardFifaStandingRow{MemberID: m.MemberID, MemberName: m.MemberName}
		}
		for _, match := range group.FifaMatches {
			home, h := byID[match.HomeMemberID]
			away, a := byID[match.AwayMemberID]
			if !h || !a {
				continue
			}
			RecordMatch(&home, match.HomeScore, match.AwayScore)
			RecordMatch(&away, match.AwayScore, match.HomeScore)
			byID[home.MemberID] = home
			byID[away.MemberID] = away
		}
		for _, r := range byID {
			group.FifaRows = append(group.FifaRows, r)
		}
		slices.SortFunc(group.FifaRows, func(a, b dto.EventLeaderboardFifaStandingRow) int {
			if c := CompareFifa(a, b); c != 0 {
				return c
			}
			return algorithm.CompareIDs(a.MemberID, b.MemberID)
		})
		for _, r := range group.FifaRows {
			advance(r.MemberID)
		}
		return
	}
	byID := map[string]dto.EventLeaderboardScoreStandingRow{}
	for _, m := range members {
		byID[m.MemberID] = dto.EventLeaderboardScoreStandingRow{MemberID: m.MemberID, MemberName: m.MemberName}
	}
	for _, entry := range group.ScoreEntries {
		if row, ok := byID[entry.MemberID]; ok {
			row.Total += entry.Value
			row.Updates++
			byID[entry.MemberID] = row
		}
	}
	for _, r := range byID {
		group.ScoreRows = append(group.ScoreRows, r)
	}
	slices.SortFunc(group.ScoreRows, func(a, b dto.EventLeaderboardScoreStandingRow) int {
		if c := CompareScore(a, b); c != 0 {
			return c
		}
		return algorithm.CompareIDs(a.MemberID, b.MemberID)
	})
	for _, r := range group.ScoreRows {
		advance(r.MemberID)
	}
}
