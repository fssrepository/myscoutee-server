package repository

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const Ideas = "ideaPosts"

type ArticleCursor struct {
	Lang      string `json:"lang"`
	Status    string `json:"status"`
	Submitted string `json:"submittedAtIso"`
	ID        string `json:"id"`
}

func articleScope(lang string, group *string) bson.M {
	return bson.M{"lang": lang, "workspaceGroupId": group}
}

func articleRows(ctx context.Context, db *mongo.Database, filter bson.M, cursor *ArticleCursor, offset, limit int64) ([]bson.M, error) {
	sort := bson.D{{Key: "submittedAtIso", Value: -1}}
	if limit > 0 {
		sort = append(sort, bson.E{Key: "_id", Value: -1})
	}
	opt := options.Find().SetSort(sort)
	if cursor != nil {
		filter["$or"] = bson.A{
			bson.M{"submittedAtIso": bson.M{"$lt": cursor.Submitted}},
			bson.M{"submittedAtIso": cursor.Submitted, "_id": bson.M{"$lt": store.MongoID(cursor.ID)}},
		}
	} else if offset > 0 {
		// Legacy page-number requests do not provide a sort key.
		opt.SetSkip(offset)
	}
	if limit > 0 {
		opt.SetLimit(limit)
	}
	return store.Find[bson.M](ctx, db.Collection(Ideas), filter, opt)
}

func LandingArticles(ctx context.Context, db *mongo.Database, lang string, group *string, preview bool, cursor *ArticleCursor, page, size int32) ([]bson.M, int64, error) {
	filter := articleScope(lang, group)
	filter["published"], filter["trashed"] = true, bson.M{"$ne": true}
	for _, key := range []string{"title", "contentHtml", "submittedAtIso"} {
		filter[key] = bson.Regex{Pattern: "\\S"}
	}
	total, err := db.Collection(Ideas).CountDocuments(ctx, filter)
	if err != nil || total == 0 {
		return nil, total, err
	}
	offset, limit := int64(max(0, page))*int64(size), int64(size)+1
	if preview {
		filter["featured"] = true
		offset, limit = 0, 8
	} else if cursor == nil && offset >= total {
		return nil, total, nil
	}
	rows, err := articleRows(ctx, db, filter, cursor, offset, limit)
	return rows, total, err
}

func Slides(ctx context.Context, db *mongo.Database, group *string) ([]bson.M, error) {
	rows, err := store.Find[bson.M](ctx, db.Collection("landingSlides"), bson.M{"workspaceGroupId": group}, options.Find().SetSort(bson.D{{Key: "index", Value: 1}}).SetProjection(bson.M{"_id": 1, "index": 1, "titleKey": 1, "title": 1, "messageKey": 1, "message": 1, "imageUrl": 1, "tone": 1, "sliceX": 1, "sliceY": 1}))
	for _, r := range rows {
		r["id"] = r["_id"]
		delete(r, "_id")
	}
	return rows, err
}

// One aggregation supplies all five admin tabs and the selected tab total.
func adminCounts(ctx context.Context, db *mongo.Database, filter bson.M) (map[string]int64, error) {
	rows, err := db.Collection(Ideas).Aggregate(ctx, bson.A{bson.M{"$match": filter}, bson.M{"$group": bson.M{"_id": bson.M{"trashed": "$trashed", "published": "$published", "featured": "$featured"}, "n": bson.M{"$sum": 1}}}})
	if err != nil {
		return nil, err
	}
	defer rows.Close(ctx)
	counts := map[string]int64{"all": 0, "trashed": 0, "published": 0, "drafts": 0, "featured": 0}
	for rows.Next(ctx) {
		var row struct {
			Flags bson.M `bson:"_id"`
			N     int64
		}
		if err = rows.Decode(&row); err != nil {
			return nil, err
		}
		if row.Flags["trashed"] == true {
			counts["trashed"] += row.N
			continue
		}
		counts["all"] += row.N
		if row.Flags["featured"] == true {
			counts["featured"] += row.N
		}
		if row.Flags["published"] == false {
			counts["drafts"] += row.N
		} else {
			counts["published"] += row.N
		}
	}
	return counts, rows.Err()
}
func AdminArticles(ctx context.Context, db *mongo.Database, lang, status string, group *string, cursor *ArticleCursor, size int32) ([]bson.M, map[string]int64, error) {
	filter := articleScope(lang, group)
	if size == 0 {
		rows, err := articleRows(ctx, db, filter, nil, 0, 0)
		return rows, nil, err
	}
	counts, err := adminCounts(ctx, db, filter)
	if err != nil || counts[status] == 0 {
		return nil, counts, err
	}
	filter["trashed"] = bson.M{"$ne": true}
	switch status {
	case "featured":
		filter["featured"] = true
	case "published":
		filter["published"] = bson.M{"$ne": false}
	case "drafts":
		filter["published"] = false
	case "trashed":
		filter["trashed"] = true
	}
	rows, err := articleRows(ctx, db, filter, cursor, 0, int64(size)+1)
	return rows, counts, err
}
