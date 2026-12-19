package document

import (
	"strings"

	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func text(stage bson.M, key string) string {
	value, _ := stage[key].(string)
	return strings.TrimSpace(value)
}

func HasLeaderboard(stage bson.M) bool {
	mode := text(stage, "tournamentLeaderboardType")
	return strings.EqualFold(mode, "score") || strings.EqualFold(mode, "fifa")
}

func IsTournamentStage(stage bson.M) bool {
	return stage["optional"] != true && (HasLeaderboard(stage) || accounts.Count(stage["tournamentGroupCapacityMin"]) > 0 || accounts.Count(stage["tournamentGroupCapacityMax"]) > 0)
}

func StageStatus(stage bson.M) string {
	switch value := strings.ToUpper(text(stage, "stageStatus")); value {
	case "RS", "SR", "F", "S", "E":
		return value
	}
	return "A"
}

func TournamentCurrentStage(items bson.A) bson.M {
	var current bson.M
	index, total := 0, 0
	for _, item := range items {
		stage, _ := item.(bson.M)
		if !IsTournamentStage(stage) {
			continue
		}
		total++
		if current == nil || StageStatus(current) == "F" {
			current, index = stage, total
		}
	}
	if current == nil {
		return nil
	}
	return bson.M{"id": text(current, "id"), "name": text(current, "name"), "stageNumber": index, "totalStages": total, "status": StageStatus(current)}
}
