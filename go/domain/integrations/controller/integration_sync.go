package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	"github.com/fssrepository/myscoutee-base/server/go/domain/integrations/config"
	base "github.com/fssrepository/myscoutee-base/server/go/domain/integrations/controller"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/controller"
	campaigns "github.com/fssrepository/myscoutee-server/go/domain/campaigns/service"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/controller"
	"github.com/fssrepository/myscoutee-server/go/domain/integrations/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"io"
	"mime"
	"mime/multipart"
	"net/http"
)

type importRequest struct {
	Items []*service.SyncItem `json:"items"`
}

func parseImport(r *http.Request) (importRequest, map[string]media.Upload, int) {
	var batch importRequest
	images := map[string]media.Upload{}
	mimeType, params, err := mime.ParseMediaType(r.Header.Get("Content-Type"))
	if err != nil {
		return batch, nil, 415
	}
	body := http.MaxBytesReader(nil, r.Body, 10<<20)
	switch mimeType {
	case "application/json":
		if json.NewDecoder(body).Decode(&batch) != nil {
			return batch, nil, 400
		}
	case "multipart/form-data":
		parts := multipart.NewReader(body, params["boundary"])
		hasRequest := false
		for {
			part, err := parts.NextPart()
			if err == io.EOF {
				break
			}
			if err != nil {
				return batch, nil, 400
			}
			data, err := io.ReadAll(part)
			if err != nil {
				return batch, nil, 400
			}
			if part.FormName() == "request" {
				if hasRequest || json.Unmarshal(data, &batch) != nil {
					return batch, nil, 400
				}
				hasRequest = true
				continue
			}
			id := service.ItemID(part.FormName())
			if _, duplicate := images[id]; duplicate || part.FileName() == "" {
				return batch, nil, 400
			}
			images[id] = media.Upload{Name: part.FileName(), ContentType: part.Header.Get("Content-Type"), Data: data}
		}
		if !hasRequest {
			return batch, nil, 400
		}
	default:
		return batch, nil, 415
	}
	return batch, images, 200
}

func importBatch(kind string, client redis.Client, store media.ObjectStore) base.ClientHandler {
	return func(c *config.Client, r *http.Request) (bson.M, int) {
		if c.Admin || c.Operator {
			return nil, 403
		}
		ctx, db, owner := r.Context(), c.Accounts.DB, c.OwnerUserID
		batch, images, status := parseImport(r)
		if status != 200 {
			return nil, status
		}
		var create service.CreateResource
		switch kind {
		case "asset":
			work := assets.LifecycleWork(c.Accounts.Roles().Outbox)
			create = func(item *service.SyncItem, id string, image *string) (string, int) {
				saved, code := work.Upsert(ctx, c.Profile, item.Asset(owner, id, image))
				if saved == nil {
					return "", code
				}
				return saved.ID, code
			}
		case "event":
			create = func(item *service.SyncItem, id string, image *string) (string, int) {
				saved, code := events.SyncEvent(ctx, c.Accounts, c.Profile, client, item.Event(owner, id, image))
				if saved == nil || saved.ID == nil {
					return "", code
				}
				return *saved.ID, code
			}
		case "campaign":
			actor, status := campaigns.Actor(ctx, db, c.Profile)
			if status != 200 {
				return nil, status
			}
			owner, _ = actor["userId"].(string)
			if owner == "" {
				return nil, 403
			}
			create = func(item *service.SyncItem, id string, image *string) (string, int) {
				if item.Kind == nil || item.Category == nil {
					return "", 400
				}
				urls := []*string{}
				if image != nil {
					urls = append(urls, image)
				}
				req := campaigns.SaveRequest{Title: *item.Title, Description: item.Description, Category: *item.Category, Kind: *item.Kind, ImageURLs: urls}
				return id, campaigns.CreateImported(ctx, db, actor, req, id)
			}
		default:
			return nil, 400
		}
		return service.Import(ctx, db, owner, kind, batch.Items, images, media.Storage{Store: store, Demo: c.Accounts.Demo}, create)
	}
}
