package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func AnonymizeTicketAudit(ctx context.Context, db *mongo.Database, user string) error {
	return store.Anonymize(ctx, db, "eventTicketAudit", user, "holderUserId", "actorUserId", "originalUsedByUserId")
}

func PurgeLeaderboard(ctx context.Context, db *mongo.Database, user string) error {
	return store.DeleteByAnyField(ctx, db, "eventLeaderboardEntries", user, "memberId", "homeMemberId", "awayMemberId", "createdUser", "updatedUser")
}

func AnonymizeSchedulerMarkers(ctx context.Context, db *mongo.Database, user string) error {
	return store.Anonymize(ctx, db, "schedulerPlanMarkers", user, "updatedUser")
}
