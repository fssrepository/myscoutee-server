package transport

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
	owner "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"net/http"
)

var Ownership = support.Binding{Name: "asset-ownership-reads", Credential: "READ_TOKEN"}

const ByOwner = "/_internal/v1/assets/ownership/by-owner"
const Media = "/_internal/v1/assets/asset-privacy/purge-owned-media"
const Records = "/_internal/v1/assets/asset-privacy/delete-owned-records"

type OwnerQuery struct {
	ID string `json:"id"`
}
type AssetID struct {
	ID string `json:"assetId"`
}

var ownershipFields = []string{"statusBeforeSuppression", "moderationStatus", "pricing", "policiesEnabled", "trashedAtIso", "imageUrl", "sourceLink", "workspaceGroupId", "id", "syncKey", "assetId", "type", "title", "subtitle", "city", "category", "capacityTotal", "quantity", "details", "routes", "policies", "visibility", "affinity", "boost", "createdDate", "createdUser", "updatedDate", "updatedUser", "status", "ownerUserId", "ownerReleasedAtIso", "requests", "version"}

func registerOwned(mux *http.ServeMux, db bootstrap.Databases) error {
	var objects media.ObjectStore
	if s := media.NewObjectStore(); s != nil {
		objects = s
	}
	if err := support.RegisterPurge(mux, db, Ownership, ByOwner, func(ctx context.Context, db *mongo.Database, q OwnerQuery) (any, error) {
		if !support.ValidPurgeIDs([]string{q.ID}) {
			return nil, support.ErrInvalid
		}
		rows, err := store.Find[bson.M](ctx, db.Collection("assets"), bson.M{"ownerUserId": q.ID}, options.Find().SetLimit(4097))
		if err != nil {
			return nil, err
		}
		if len(rows) > 4096 {
			return nil, support.ErrInvalid
		}
		out := make([]bson.M, 0, len(rows))
		for _, row := range rows {
			dto := make(bson.M, len(ownershipFields))
			for _, key := range ownershipFields {
				dto[key] = row[key]
			}
			switch id := row["_id"].(type) {
			case string:
				dto["id"] = id
			case bson.ObjectID:
				dto["id"] = id.Hex()
			}
			out = append(out, dto)
		}
		return out, nil
	}); err != nil {
		return err
	}
	if err := support.RegisterPurge(mux, db, Privacy, Media, func(ctx context.Context, db *mongo.Database, q support.PurgeIDs) (any, error) {
		if !q.Valid() {
			return nil, support.ErrInvalid
		}
		rows, err := store.Find[bson.M](ctx, db.Collection("assets"), bson.M{"assetId": bson.M{"$in": q.IDs}}, options.Find().SetProjection(bson.M{"imageUrl": 1}))
		if err != nil {
			return nil, err
		}
		p, _ := support.Verified(ctx)
		return support.Receipt{Completed: true}, owner.DeleteAssetMedia(ctx, media.Storage{Store: objects, Demo: p.Mode == support.Demo}, rows)
	}); err != nil {
		return err
	}
	return support.RegisterPurge(mux, db, Privacy, Records, func(ctx context.Context, db *mongo.Database, q support.PurgeIDs) (any, error) {
		if !q.Valid() {
			return nil, support.ErrInvalid
		}
		_, err := db.Collection("assets").DeleteMany(ctx, bson.M{"assetId": bson.M{"$in": q.IDs}})
		return support.Receipt{Completed: true}, err
	})
}
