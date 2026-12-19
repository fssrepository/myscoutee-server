package config

import (
	"context"
	"github.com/fssrepository/myscoutee-server/go/domain/content/repository"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func EnsureIndexes(ctx context.Context, db *mongo.Database) error {
	index := func(name string, keys bson.D) mongo.IndexModel {
		opt := options.Index().SetName(name)
		switch name {
		case "country_partition_code":
			opt.SetUnique(true).SetSparse(true)
		case "idea_post_content_lang", "country_partition_key", "feed_viewer_post":
			opt.SetUnique(true)
		}
		return mongo.IndexModel{Keys: keys, Options: opt}
	}
	views := index("feed_viewer_post", bson.D{{Key: "postId", Value: 1}, {Key: "userId", Value: 1}})
	for name, indexes := range map[string][]mongo.IndexModel{
		"helpCenterAudit": {
			index("help_audit_created", bson.D{{Key: "createdDate", Value: -1}}),
			index("help_audit_revision_created", bson.D{{Key: "revisionId", Value: 1}, {Key: "createdDate", Value: -1}}),
			index("help_audit_document_created", bson.D{{Key: "documentType", Value: 1}, {Key: "createdDate", Value: -1}}),
		},
		"ideaPosts": {
			index("idea_post_content_lang", bson.D{{Key: "contentKey", Value: 1}, {Key: "lang", Value: 1}}),
			index("idea_post_lang_submitted", bson.D{{Key: "lang", Value: 1}, {Key: "submittedAtIso", Value: -1}}),
			index("idea_post_lang_published_submitted", bson.D{{Key: "lang", Value: 1}, {Key: "published", Value: 1}, {Key: "submittedAtIso", Value: -1}}),
			index("idea_post_public_page", bson.D{{Key: "lang", Value: 1}, {Key: "published", Value: 1}, {Key: "submittedAtIso", Value: -1}, {Key: "_id", Value: -1}}),
			index("idea_post_public_featured_preview", bson.D{{Key: "lang", Value: 1}, {Key: "published", Value: 1}, {Key: "featured", Value: 1}, {Key: "submittedAtIso", Value: -1}, {Key: "_id", Value: -1}}),
			index("idea_post_published_submitted", bson.D{{Key: "published", Value: 1}, {Key: "submittedAtIso", Value: -1}}),
			index("idea_post_featured_submitted", bson.D{{Key: "featured", Value: 1}, {Key: "published", Value: 1}, {Key: "submittedAtIso", Value: -1}}),
			index("idea_post_trashed_submitted", bson.D{{Key: "trashed", Value: 1}, {Key: "submittedAtIso", Value: -1}}),
		},
		"countryPartitions": {
			index("country_partition_key", bson.D{{Key: "partitionKey", Value: 1}}),
			index("country_partition_code", bson.D{{Key: "countryCode", Value: 1}}),
			index("country_partition_geometry", bson.D{{Key: "geometry", Value: "2dsphere"}}),
		},
		repository.Posts: {
			index("feed_location", bson.D{{Key: "locationGeo", Value: "2dsphere"}}),
			index("feed_media", bson.D{{Key: "imageUrls", Value: 1}}),
			index("feed_owner_buckets", bson.D{{Key: "creatorUserId", Value: 1}, {Key: "deleted", Value: 1}, {Key: "moderationStatus", Value: 1}}),
		},
		"photoFeedViews": {views},
		"contentModerationItems": {
			index("moderation_page", bson.D{{Key: "category", Value: 1}, {Key: "status", Value: 1}, {Key: "_id", Value: 1}}),
			index("moderation_all_page", bson.D{{Key: "status", Value: 1}, {Key: "_id", Value: 1}}),
			index("moderation_due", bson.D{{Key: "status", Value: 1}, {Key: "submittedAtIso", Value: 1}}),
		},
	} {
		if _, err := db.Collection(name).Indexes().CreateMany(ctx, indexes); err != nil {
			return err
		}
	}
	return nil
}
