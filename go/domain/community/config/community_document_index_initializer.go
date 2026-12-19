package config

import (
	"context"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func EnsureIndexes(ctx context.Context, db *mongo.Database) error {
	if _, err := db.Collection("communityScheduledTasks").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "baseGroupId", Value: 1}, {Key: "enabled", Value: 1}, {Key: "nextDueAtIso", Value: 1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("community_task_due")},
	}); err != nil {
		return err
	}
	if _, err := db.Collection("serviceOfferings").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "baseGroupId", Value: 1}, {Key: "status", Value: 1}, {Key: "ownerAccountId", Value: 1}, {Key: "updatedAtIso", Value: -1}}, Options: options.Index().SetName("service_base_status_owner")},
		{Keys: bson.D{{Key: "imageUrls", Value: 1}}, Options: options.Index().SetName("service_images")},
	}); err != nil {
		return err
	}
	if _, err := db.Collection("communityProviders").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "enabled", Value: 1}, {Key: "sortOrder", Value: 1}, {Key: "name", Value: 1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("community_provider_enabled_sort")},
	}); err != nil {
		return err
	}
	if _, err := db.Collection("serviceCases").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "participantAccountIds", Value: 1}, {Key: "status", Value: 1}, {Key: "updatedAtIso", Value: -1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("case_participant_updated")},
		{Keys: bson.D{{Key: "communityId", Value: 1}, {Key: "status", Value: 1}, {Key: "updatedAtIso", Value: -1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("case_community_updated")},
		{Keys: bson.D{{Key: "attentionAccountIds", Value: 1}, {Key: "status", Value: 1}}, Options: options.Index().SetName("case_attention")},
	}); err != nil {
		return err
	}
	if _, err := db.Collection("communityAnnouncements").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "communityId", Value: 1}, {Key: "status", Value: 1}, {Key: "publishedAtIso", Value: -1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("announcement_group_status_date")},
		{Keys: bson.D{{Key: "communityId", Value: 1}, {Key: "status", Value: 1}, {Key: "publishedAtIso", Value: -1}, {Key: "createdAtIso", Value: -1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("announcement_group_status_page")},
		{Keys: bson.D{{Key: "communityId", Value: 1}, {Key: "status", Value: 1}, {Key: "voting", Value: 1}, {Key: "publishedAtIso", Value: -1}, {Key: "createdAtIso", Value: -1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("announcement_group_status_voting_date")},
		{Keys: bson.D{{Key: "voteCounters.expiresAtIso", Value: 1}}, Options: options.Index().SetName("announcement_vote_counter_deadline")},
		{Keys: bson.D{{Key: "status", Value: 1}, {Key: "voting", Value: 1}, {Key: "deadlineIso", Value: 1}, {Key: "closureNotifiedAtIso", Value: 1}}, Options: options.Index().SetName("announcement_closure")},
		{Keys: bson.D{{Key: "attachments.url", Value: 1}}, Options: options.Index().SetName("announcement_attachment")},
		{Keys: bson.D{{Key: "documentCleanupPending", Value: 1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("announcement_document_cleanup").SetPartialFilterExpression(bson.M{"documentCleanupPending": true})},
	}); err != nil {
		return err
	}
	return nil
}
