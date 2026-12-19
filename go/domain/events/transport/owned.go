package transport

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
	owner "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"net/http"
)

const root = "/_internal/v1/events/event-privacy/"
const FindOwned = root + "find-owned-events-for-purge"
const DeleteOwned = root + "purge-owned-events"
const AssetMembers = root + "purge-asset-memberships"
const Resources = root + "purge-activity-resources"

type Target struct {
	ID       store.MongoID `bson:"_id" json:"id"`
	SourceID string        `bson:"sourceId" json:"sourceId"`
}
type Targets struct {
	Targets []Target `json:"targets"`
}
type Owned struct {
	Scope     support.JobScope `json:"scope"`
	Documents []string         `json:"documentIds"`
	Sources   []string         `json:"sources"`
}
type ResourceCommand struct {
	support.UserCommand
	EventIDs []string `json:"eventIds"`
	AssetIDs []string `json:"assetIds"`
}

func registerOwned(mux *http.ServeMux, db bootstrap.Databases) error {
	var objects media.ObjectStore
	if s := media.NewObjectStore(); s != nil {
		objects = s
	}
	if err := support.RegisterPurge(mux, db, Privacy, FindOwned, func(ctx context.Context, db *mongo.Database, q support.UserCommand) (any, error) {
		if !q.Valid() {
			return nil, support.ErrInvalid
		}
		targets, err := store.Find[Target](ctx, db.Collection("events"), bson.M{"$or": bson.A{bson.M{"ownerUserId": q.UserID}, bson.M{"creatorUserId": q.UserID}}}, options.Find().SetProjection(bson.M{"sourceId": 1}).SetLimit(4097))
		if len(targets) > 4096 {
			return nil, support.ErrInvalid
		}
		if targets == nil {
			targets = []Target{}
		}
		return Targets{targets}, err
	}); err != nil {
		return err
	}
	if err := support.RegisterPurge(mux, db, Privacy, DeleteOwned, func(ctx context.Context, db *mongo.Database, q Owned) (any, error) {
		if !q.Scope.Valid() || !support.ValidPurgeIDs(q.Documents) || !support.ValidPurgeIDs(q.Sources) {
			return nil, support.ErrInvalid
		}
		ids := make(bson.A, 0, len(q.Documents))
		for _, id := range q.Documents {
			ids = append(ids, store.MongoID(id))
		}
		var events []bson.M
		if len(ids) > 0 {
			var err error
			events, err = store.Find[bson.M](ctx, db.Collection("events"), bson.M{"_id": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"imageUrl": 1}))
			if err != nil {
				return nil, err
			}
		}
		p, _ := support.Verified(ctx)
		return support.Receipt{Completed: true}, owner.DeleteOwnedEvents(ctx, db, media.Storage{Store: objects, Demo: p.Mode == support.Demo}, events, ids, q.Sources)
	}); err != nil {
		return err
	}
	if err := support.RegisterPurge(mux, db, Privacy, AssetMembers, func(ctx context.Context, db *mongo.Database, q support.PurgeIDs) (any, error) {
		if !q.Valid() {
			return nil, support.ErrInvalid
		}
		return support.Receipt{Completed: true}, owner.PurgeMemberships(ctx, db, "asset", q.IDs)
	}); err != nil {
		return err
	}
	return support.RegisterPurge(mux, db, Privacy, Resources, func(ctx context.Context, db *mongo.Database, q ResourceCommand) (any, error) {
		if !q.Valid() || !support.ValidPurgeIDs(q.EventIDs) || !support.ValidPurgeIDs(q.AssetIDs) {
			return nil, support.ErrInvalid
		}
		return support.Receipt{Completed: true}, owner.PurgeActivityResources(ctx, db, q.UserID, q.EventIDs, q.AssetIDs)
	})
}
