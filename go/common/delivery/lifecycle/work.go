package lifecycle

import (
	"context"
	"errors"
	"time"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func EnsureIndex(ctx context.Context, collection *mongo.Collection) error {
	if _, err := collection.UpdateMany(ctx, bson.M{"version": bson.M{"$exists": false}}, bson.M{"$set": bson.M{"version": int64(0)}}); err != nil {
		return err
	}
	_, err := collection.Indexes().CreateOne(ctx, mongo.IndexModel{Keys: bson.D{{Key: "lifecycleWork.id", Value: 1}}, Options: options.Index().SetSparse(true)})
	return err
}

// A concurrent retry may have acknowledged this exact delivery already.
func Complete(ctx context.Context, collection *mongo.Collection, id any, key string) error {
	_, err := collection.UpdateOne(ctx, bson.M{"_id": id, "lifecycleWork.id": key}, bson.M{"$pull": bson.M{"lifecycleWork": bson.M{"id": key}}, "$inc": bson.M{"version": int64(1)}})
	return err
}

type Recovery struct {
	Name, Collection string
	Projection       bson.M
	Deliver          func(context.Context, *mongo.Database, bson.M) error
}

func (w Recovery) Watch(stream *changes.Changes, db *mongo.Database) {
	stream.Watch(changes.Subscription{Name: w.Name, Collections: []string{w.Collection}, Fields: []string{"lifecycleWork"}, Run: func(ctx context.Context) (time.Time, error) { return w.Recover(ctx, db) }})
}

func (w Recovery) Recover(ctx context.Context, db *mongo.Database) (time.Time, error) {
	pending := bson.M{"lifecycleWork.0": bson.M{"$exists": true}}
	collection := db.Collection(w.Collection)
	rows, err := store.Find[bson.M](ctx, collection, pending, options.Find().SetProjection(w.Projection).SetLimit(20))
	if err != nil {
		return time.Time{}, err
	}
	var failure error
	for _, row := range rows {
		failure = errors.Join(failure, w.Deliver(ctx, db, row))
	}
	if len(rows) == 0 {
		return time.Time{}, nil
	}
	err = collection.FindOne(ctx, pending, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if errors.Is(err, mongo.ErrNoDocuments) {
		return time.Time{}, nil
	}
	return time.Now().Add(10 * time.Second), errors.Join(failure, err)
}

func Revision(value any) int64 {
	switch n := value.(type) {
	case int32:
		return int64(n)
	case int64:
		return n
	case int:
		return int64(n)
	}
	return -1
}
