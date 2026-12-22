//go:build integration

// Package testdb isolates each integration test in a disposable local database.
package testdb

import (
	"context"
	"os"
	"strconv"
	"testing"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

// Only accept loopback ports. Never inherit the running application's databases.
func address(t *testing.T, key string) string {
	t.Helper()
	port, err := strconv.ParseUint(os.Getenv(key), 10, 16)
	if err != nil || port == 0 {
		t.Fatalf("set %s to the port of a disposable local instance", key)
	}
	return "127.0.0.1:" + strconv.FormatUint(port, 10)
}

func Open(t *testing.T) *mongo.Database {
	t.Helper()
	// Match the BSON decoding used by bootstrap.connect for nested event stages.
	opts := options.Client().
		SetBSONOptions(&options.BSONOptions{DefaultDocumentM: true, ObjectIDAsHexString: true}).
		SetHosts([]string{address(t, "MYSCOUTEE_TEST_MONGO_PORT")}).
		SetDirect(true).
		SetServerSelectionTimeout(4 * time.Second).
		SetTimeout(10 * time.Second)
	client, err := mongo.Connect(opts)
	if err != nil {
		t.Fatal(err)
	}
	db := client.Database("myscoutee_test_" + bson.NewObjectID().Hex())
	t.Cleanup(func() {
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		if err := db.Drop(ctx); err != nil {
			t.Error(err)
		}
		if err := client.Disconnect(ctx); err != nil {
			t.Error(err)
		}
	})
	return db
}

func Insert(t *testing.T, db *mongo.Database, collection string, rows ...bson.M) {
	t.Helper()
	if _, err := db.Collection(collection).InsertMany(t.Context(), rows); err != nil {
		t.Fatalf("insert %s: %v", collection, err)
	}
}

func Count(t *testing.T, db *mongo.Database, collection string, filter bson.M, want int64) {
	t.Helper()
	n, err := db.Collection(collection).CountDocuments(t.Context(), filter)
	if err != nil {
		t.Fatal(err)
	}
	if n != want {
		t.Errorf("%s matching %v: got %d, want %d", collection, filter, n, want)
	}
}

func Redis(t *testing.T) redis.Client {
	t.Helper()
	ctx := t.Context()
	client := redis.New(address(t, "MYSCOUTEE_TEST_REDIS_PORT"))
	t.Cleanup(func() {
		if err := client.Close(); err != nil {
			t.Error(err)
		}
	})
	if !client.Ready(ctx) {
		t.Fatal("test Redis is unavailable")
	}
	return client
}
