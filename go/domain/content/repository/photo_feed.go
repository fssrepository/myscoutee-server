package repository

import (
	"context"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/content/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const Posts = "photoFeedPosts"

func visible(viewer bson.M, status string) bson.M {
	filter := bson.M{"deleted": bson.M{"$ne": true}, "workspaceGroupId": viewer["workspaceGroupId"], "creatorUserId": viewer["userId"], "moderationStatus": status}
	if status == "public" || status == "seen" {
		filter["moderationStatus"] = "accepted"
		filter["creatorUserId"] = bson.M{"$ne": viewer["userId"]}
	}
	return filter
}
func filterSeen(p bson.A, viewer bson.M, status string) bson.A {
	if status != "public" && status != "seen" {
		return p
	}
	lookup := bson.M{"from": "photoFeedViews", "localField": "_id", "foreignField": "postId", "pipeline": bson.A{bson.M{"$match": bson.M{"userId": viewer["userId"]}}, bson.M{"$project": bson.M{"_id": 1}}}, "as": "viewerSeen"}
	return append(p, bson.M{"$lookup": lookup}, bson.M{"$match": bson.M{"viewerSeen.0": bson.M{"$exists": status == "seen"}}})
}
func CountFeed(ctx context.Context, db *mongo.Database, viewer bson.M, status string) (int64, error) {
	p := filterSeen(bson.A{bson.M{"$match": visible(viewer, status)}, bson.M{"$project": bson.M{"_id": 1}}}, viewer, status)
	c, err := db.Collection(Posts).Aggregate(ctx, append(p, bson.M{"$count": "total"}))
	if err != nil {
		return 0, err
	}
	defer c.Close(ctx)
	var count struct{ Total int64 }
	if c.Next(ctx) {
		err = c.Decode(&count)
	} else {
		err = c.Err()
	}
	return count.Total, err
}
func MarkSeen(ctx context.Context, db *mongo.Database, viewer bson.M, ids []string) error {
	filter := visible(viewer, "public")
	filter["_id"] = bson.M{"$in": ids}
	c, err := db.Collection(Posts).Find(ctx, filter, options.Find().SetProjection(bson.M{"_id": 1}))
	if err != nil {
		return err
	}
	defer c.Close(ctx)
	uid := viewer["userId"].(string)
	stamp := util.ISO(time.Now())
	var writes []mongo.WriteModel
	for c.Next(ctx) {
		id, ok := c.Current.Lookup("_id").StringValueOK()
		if !ok {
			continue
		}
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(bson.M{"_id": uid + ":" + id}).SetUpdate(bson.M{"$setOnInsert": bson.M{"userId": uid, "postId": id, "seenAtIso": stamp}}).SetUpsert(true))
	}
	if err = c.Err(); err != nil || len(writes) == 0 {
		return err
	}
	_, err = db.Collection("photoFeedViews").BulkWrite(ctx, writes, options.BulkWrite().SetOrdered(false))
	return err
}
func FeedPage(ctx context.Context, db *mongo.Database, viewer bson.M, status string, lat, lon float64, cursor *dto.FeedCursor, limit int) ([]bson.M, error) {
	geo := bson.M{"near": bson.M{"type": "Point", "coordinates": bson.A{lon, lat}}, "query": visible(viewer, status), "key": "locationGeo", "distanceField": "distanceMeters", "spherical": true}
	p := bson.A{bson.M{"$geoNear": geo}, bson.M{"$set": bson.M{"distanceBucket": bson.M{"$floor": bson.M{"$divide": bson.A{"$distanceMeters", 5000}}}}}}
	if cursor != nil {
		p = append(p, bson.M{"$match": bson.M{"$or": bson.A{
			bson.M{"distanceBucket": bson.M{"$gt": cursor.Bucket}},
			bson.M{"distanceBucket": cursor.Bucket, "createdAtIso": bson.M{"$lt": cursor.CreatedAtISO}},
			bson.M{"distanceBucket": cursor.Bucket, "createdAtIso": cursor.CreatedAtISO, "_id": bson.M{"$gt": cursor.ID}},
		}}})
	}
	p = filterSeen(p, viewer, status)
	p = append(p, bson.M{"$sort": bson.D{{Key: "distanceBucket", Value: 1}, {Key: "createdAtIso", Value: -1}, {Key: "_id", Value: 1}}}, bson.M{"$limit": limit})
	c, err := db.Collection(Posts).Aggregate(ctx, p)
	if err != nil {
		return nil, err
	}
	rows := []bson.M{}
	err = c.All(ctx, &rows)
	return rows, err
}
