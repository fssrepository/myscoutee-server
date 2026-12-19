package service

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	paths "github.com/fssrepository/myscoutee-base/server/go/domain/media/api"
	media "github.com/fssrepository/myscoutee-server/go/domain/media/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"maps"
	"slices"
	"strings"
	"time"
)

type SaveRequest struct {
	ID                    *string
	Title, Kind, Category string
	Description           *string
	ImageURLs             []*string
	Attachments           []media.DocumentAttachment
	Version               *int64
}

func Save(ctx context.Context, db *mongo.Database, viewer bson.M, r SaveRequest) (bson.M, int) {
	return save(ctx, db, viewer, r, "")
}

func CreateImported(ctx context.Context, db *mongo.Database, viewer bson.M, r SaveRequest, id string) int {
	if id == "" || r.ID != nil {
		return 400
	}
	_, code := save(ctx, db, viewer, r, id)
	return code
}

func save(ctx context.Context, db *mongo.Database, viewer bson.M, r SaveRequest, id string) (bson.M, int) {
	title := strings.TrimSpace(r.Title)
	if title == "" || util.Length(title) > 120 || r.Description == nil || util.Length(*r.Description) > 4000 ||
		!slices.Contains([]string{"work", "business", "both"}, r.Kind) || !slices.Contains([]string{"technology", "creative", "services", "education", "community", "other"}, r.Category) ||
		r.ImageURLs == nil || len(r.ImageURLs) > 4 || slices.Contains(r.ImageURLs, nil) {
		return nil, 400
	}
	var old bson.M
	imported := id != ""
	if !imported && r.ID == nil {
		id = util.UUID()
	}
	if r.ID != nil {
		id = *r.ID
		var status int
		old, status = visible(ctx, db, viewer, id)
		if status != 200 {
			return nil, status
		}
		if old["ownerUserId"] != viewer["userId"] || old["status"] == "trash" {
			return nil, 403
		}
		if (old["version"] == nil) != (r.Version == nil) || r.Version != nil && integer(old, "version") != *r.Version {
			return nil, 409
		}
	}
	uid := mapper.Text(viewer, "userId")
	images := []string{}
	for _, url := range r.ImageURLs {
		if !paths.OwnedImageReference(*url, uid) {
			return nil, 400
		}
		images = append(images, *url)
	}
	if len(r.Attachments) > 10 {
		return nil, 400
	}
	var existing struct {
		Attachments []media.DocumentAttachment `bson:"attachments"`
	}
	if old != nil {
		raw, err := bson.Marshal(old)
		if err != nil || bson.Unmarshal(raw, &existing) != nil {
			return nil, 503
		}
	}
	files := bson.A{}
	for _, f := range r.Attachments {
		if !f.Valid([]string{uid}, existing.Attachments) {
			return nil, 400
		}
		files = append(files, bson.M{"name": f.Name, "url": f.URL, "mimeType": *f.MimeType, "sizeBytes": f.SizeBytes})
	}
	now := util.ISO(time.Now().UTC())
	row := bson.M{"_id": id, "workspaceGroupId": viewer["workspaceGroupId"], "ownerUserId": uid, "title": title, "description": strings.TrimSpace(*r.Description), "kind": r.Kind, "category": r.Category, "imageUrls": images, "attachments": files, "status": "draft", "createdAtIso": now, "updatedAtIso": now}
	if old != nil {
		row["status"], row["createdAtIso"] = old["status"], old["createdAtIso"]
	}
	if imported {
		return nil, persist(ctx, db, row, nil)
	}
	return saveResult(ctx, db, viewer, row, old)
}
func Action(ctx context.Context, db *mongo.Database, viewer bson.M, id, action string) (bson.M, int) {
	old, status := visible(ctx, db, viewer, id)
	if status != 200 {
		return nil, status
	}
	if old["ownerUserId"] != viewer["userId"] {
		return nil, 403
	}
	next := ""
	switch {
	case action == "publish" && old["status"] == "draft":
		next = "published"
	case action == "unpublish" && old["status"] == "published", action == "restore" && old["status"] == "trash":
		next = "draft"
	case action == "trash" && old["status"] != "trash":
		next = "trash"
	default:
		return nil, 400
	}
	row := maps.Clone(old)
	row["status"], row["updatedAtIso"] = next, util.ISO(time.Now().UTC())
	return saveResult(ctx, db, viewer, row, old)
}
