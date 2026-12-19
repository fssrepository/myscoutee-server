package service

import (
	"context"
	"fmt"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/algorithm"
	"github.com/fssrepository/myscoutee-server/go/domain/events/document"
	"github.com/fssrepository/myscoutee-server/go/domain/events/mapper"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

// The scheduler considers leaderboard stages and stages with a concrete group
// count. The current-stage badge has its own optional-stage rule.
func scheduledTournamentStage(stage bson.M) bool {
	capacity := int32(accounts.Count(stage["capacityMax"]))
	return document.HasLeaderboard(stage) || algorithm.CountForIncoming(int32(accounts.Count(stage["tournamentGroupCapacityMin"])), int32(accounts.Count(stage["tournamentGroupCapacityMax"])), capacity, capacity) > 0
}

func scheduledStageDate(value string) *time.Time {
	if instant := util.ParseExactInstant(value); instant != nil {
		return instant
	}
	for _, layout := range []string{"2006-01-02T15:04:05", "2006-01-02T15:04"} {
		if wall, err := time.Parse(layout, value); err == nil {
			instant := util.ResolveLocalTime(wall, time.Local, nil)
			return &instant
		}
	}
	return nil
}

func reviewStage(stage bson.M, canStart, closing bool, now time.Time, stamp string) bool {
	if !scheduledTournamentStage(stage) || document.StageStatus(stage) != "A" {
		return false
	}
	status, reason := "RS", "awaiting-tournament-start"
	if closing {
		end := scheduledStageDate(memberText(stage, "endAt"))
		if end == nil || end.After(now) {
			return false
		}
		status, reason = "SR", "stage-ended"
	} else {
		if !canStart || memberText(stage, "stageStatusUpdatedAt") != "" || memberText(stage, "stageFinalizedAt") != "" {
			return false
		}
		start := scheduledStageDate(memberText(stage, "startAt"))
		if start == nil || !start.After(now) {
			return false
		}
	}
	stage["stageStatus"], stage["stageStatusReason"], stage["stageStatusUpdatedAt"] = status, reason, stamp
	stage["stageFinalizedAt"], stage["stageFinalizedByUserId"] = nil, nil
	return true
}

type reviewKey struct{ owner, stage string }

func reviewStagePass(ctx context.Context, db *mongo.Database, rows []bson.M, states stageRuntimes, now time.Time) (int, error) {
	closing := states != nil
	changed := map[reviewKey]bool{}
	stamp := util.ISO(now)
	for _, event := range rows {
		id := memberText(event, "sourceId")
		if id == "" || StoredStatus(event) != "A" {
			continue
		}
		stages, err := mapper.RuntimeStages(event)
		if err != nil {
			return 0, err
		}
		if closing {
			states.apply(id, stages)
		}
		write, canStart := false, true
		for _, item := range stages {
			stage, _ := item.(bson.M)
			allowed := canStart
			canStart = document.StageStatus(stage) == "F"
			if !reviewStage(stage, allowed, closing, now, stamp) {
				continue
			}
			key := reviewKey{id, memberText(stage, "id")}
			if runtime := states[id][key.stage]; closing && runtime != nil && !changed[key] {
				patch := bson.M{"stageStatus": stage["stageStatus"], "stageStatusReason": stage["stageStatusReason"], "stageStatusUpdatedAt": stamp, "updatedDate": stamp, "updatedUser": "scheduler"}
				if _, code := saveStageRecord(ctx, db.Collection("activitySubEventStageRuntime"), runtime, patch); code != 200 {
					return 0, fmt.Errorf("updating tournament stage runtime (%d)", code)
				}
			}
			changed[key] = true
			write = true
		}
		stored, _ := event["subEvents"].(bson.A)
		if !write || closing && len(stored) == 0 {
			continue
		}
		version := eventRevision(event["version"]) + 1
		patch := bson.M{"subEvents": stages, "currentStage": document.TournamentCurrentStage(stages), "updatedDate": stamp, "updatedUser": "scheduler", "version": version}
		result, err := db.Collection("events").UpdateOne(ctx, bson.M{"_id": event["_id"], "version": event["version"]}, bson.M{"$set": patch})
		if err != nil {
			return 0, err
		}
		if result.MatchedCount == 0 {
			return 0, fmt.Errorf("tournament changed during stage review")
		}
		event["version"], event["subEvents"] = version, stages
	}
	return len(changed), nil
}

func ReviewTournamentStages(ctx context.Context, db *mongo.Database, scope bson.M, now time.Time) (int, error) {
	filter := bson.M{"workspaceGroupId": scope, "$or": bson.A{bson.M{"subEvents.0": bson.M{"$exists": true}}, bson.M{"subEventDefinitions.0": bson.M{"$exists": true}}}}
	fields := bson.M{"sourceId": 1, "version": 1, "status": 1, "startAtIso": 1, "capacityMax": 1, "subEvents": 1, "subEventsEnabled": 1, "subEventDefinitions": 1}
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), filter, options.Find().SetProjection(fields))
	if err != nil {
		return 0, err
	}
	starts, err := reviewStagePass(ctx, db, rows, nil, now)
	if err != nil {
		return 0, err
	}
	var owners []string
	for _, row := range rows {
		owners = append(owners, memberText(row, "sourceId"))
	}
	states, err := loadStageRuntimes(ctx, db, util.DistinctIDs(owners))
	if err != nil {
		return 0, err
	}
	closed, err := reviewStagePass(ctx, db, rows, states, now)
	return starts + closed, err
}
