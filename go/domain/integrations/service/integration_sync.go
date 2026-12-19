package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	base "github.com/fssrepository/myscoutee-base/server/go/domain/integrations/service"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	assetdto "github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	eventdto "github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"maps"
	"regexp"
	"slices"
	"strings"
	"time"
)

// Only fields exposed by the three integration DTOs can reach the editors.
type SyncItem struct {
	ID                  *string                     `json:"id"`
	Type                *string                     `json:"type"`
	Title               *string                     `json:"title"`
	Subtitle            *string                     `json:"subtitle"`
	Category            *string                     `json:"category"`
	City                *string                     `json:"city"`
	CapacityTotal       *int32                      `json:"capacityTotal"`
	Quantity            *int32                      `json:"quantity"`
	Details             *string                     `json:"details"`
	SourceLink          *string                     `json:"sourceLink"`
	Routes              []string                    `json:"routes"`
	Visibility          *string                     `json:"visibility"`
	StartAt             *string                     `json:"startAt"`
	EndAt               *string                     `json:"endAt"`
	Location            *string                     `json:"location"`
	CapacityMin         *int32                      `json:"capacityMin"`
	CapacityMax         *int32                      `json:"capacityMax"`
	Status              *string                     `json:"status"`
	Topics              []string                    `json:"topics"`
	Mode                *string                     `json:"mode"`
	MingleConfiguration *shared.MingleConfiguration `json:"mingleConfiguration"`
	Kind                *string                     `json:"kind"`
	Description         *string                     `json:"description"`
}

var syncID = regexp.MustCompile("^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")

func ItemID(v string) string { return strings.ToLower(strings.TrimSpace(v)) }
func input(v *string) string {
	if v == nil {
		return ""
	}
	return *v
}
func between(x *int32, min, max int32) bool { return x != nil && *x >= min && *x <= max }
func (s *SyncItem) validate(kind, id string, seen map[string]bool) string {
	if s == nil {
		return "item_required"
	}
	if !syncID.MatchString(id) {
		return "id_must_be_uuid"
	}
	if seen[id] {
		return "duplicate_id_in_batch"
	}
	seen[id] = true
	if strings.TrimSpace(input(s.Title)) == "" {
		return "title_required"
	}
	switch kind {
	case "asset":
		k := strings.TrimSpace(input(s.Type))
		if !assets.ValidAssetType(k) {
			return "valid_type_required"
		}
		if s.CapacityTotal == nil || *s.CapacityTotal < 1 {
			return "capacity_total_must_be_positive"
		}
		if s.Quantity == nil || *s.Quantity < 1 {
			return "quantity_must_be_positive"
		}
		if k == "Accommodation" && util.FirstNonBlank(s.Routes...) == "" {
			return "accommodation_location_required"
		}
	case "event":
		if strings.TrimSpace(input(s.Subtitle)) == "" {
			return "subtitle_required"
		}
		start, e1 := time.Parse(time.RFC3339Nano, strings.TrimSpace(input(s.StartAt)))
		end, e2 := time.Parse(time.RFC3339Nano, strings.TrimSpace(input(s.EndAt)))
		if e1 != nil || e2 != nil {
			return "valid_start_and_end_required"
		}
		if !end.After(start) {
			return "end_must_be_after_start"
		}
		if s.CapacityMin == nil || *s.CapacityMin < 0 {
			return "capacity_min_must_be_non_negative"
		}
		if s.CapacityMax == nil || *s.CapacityMax < *s.CapacityMin {
			return "capacity_max_must_not_be_less_than_min"
		}
		mode := input(s.Mode)
		if strings.TrimSpace(mode) != "" && !slices.Contains([]string{"Casual", "Tournament", "Mingle"}, mode) {
			return "invalid_event_mode"
		}
		if c := s.MingleConfiguration; c != nil && (mode != "Mingle" || !between(c.GroupSize, 2, 20) || !between(c.PlannedRounds, 1, 100) || !between(c.RoundDurationMinutes, 1, 240) || !between(c.BreakDurationMinutes, 0, 60) || c.RequireGenderBalance == nil) {
			return "invalid_mingle_configuration"
		}
	}
	return ""
}

func (s *SyncItem) Asset(owner, id string, image *string) assetdto.AssetUpsertRequest {
	return assetdto.AssetUpsertRequest{UserID: owner, Asset: &assetdto.AssetWrite{ID: id, Type: input(s.Type), Title: *s.Title, Subtitle: input(s.Subtitle), Category: input(s.Category), City: input(s.City), CapacityTotal: *s.CapacityTotal, Quantity: s.Quantity, Details: input(s.Details), ImageURL: input(image), SourceLink: input(s.SourceLink), Routes: s.Routes, Visibility: input(s.Visibility)}}
}
func (s *SyncItem) Event(owner, id string, image *string) *eventdto.EventSyncRequest {
	status, blind, frequency, kind, mode := "A", "Open Event", "One-time", "main", input(s.Mode)
	if strings.EqualFold(strings.TrimSpace(input(s.Status)), "draft") {
		status = "DR"
	}
	if strings.TrimSpace(mode) == "" {
		mode = "Casual"
	}
	mingle := mode == "Mingle"
	return &eventdto.EventSyncRequest{ID: &id, UserID: &owner, CreatorUserID: &owner, Status: &status, Title: s.Title, Subtitle: s.Subtitle, Visibility: s.Visibility, BlindMode: &blind, StartAtISO: s.StartAt, EndAtISO: s.EndAt, ImageURL: image, SourceLink: s.SourceLink, Location: s.Location, CapacityMin: s.CapacityMin, CapacityMax: s.CapacityMax, CapacityTotal: s.CapacityMax, Frequency: &frequency, EventType: &kind, Topics: &s.Topics, SubEventsEnabled: &mingle, Mode: &mode, MingleConfiguration: s.MingleConfiguration}
}

type resourceMapping struct {
	External string `bson:"externalId"`
	Internal string `bson:"internalId"`
}

func allocate(ctx context.Context, db *mongo.Database, owner, kind, id string) (string, error) {
	key := bson.M{"ownerUserId": owner, "resourceType": kind, "externalId": id}
	now := util.ISO(time.Now().UTC())
	update := bson.M{"$setOnInsert": bson.M{"_id": util.UUID(), "internalId": util.UUID(), "createdAtIso": now}, "$set": bson.M{"updatedAtIso": now}}
	var mapping resourceMapping
	err := db.Collection(externalIDs).FindOneAndUpdate(ctx, key, update, options.FindOneAndUpdate().SetUpsert(true).SetReturnDocument(options.After)).Decode(&mapping)
	return mapping.Internal, err
}

// Resolve retries in two projected reads, independent of the number of items.
func previousImports(ctx context.Context, db *mongo.Database, owner, kind string, ids map[string]bool) (map[string]string, map[string]bool, error) {
	previous, exists := map[string]string{}, map[string]bool{}
	if len(ids) == 0 {
		return previous, exists, nil
	}
	rows, err := store.Find[resourceMapping](ctx, db.Collection(externalIDs), bson.M{"ownerUserId": owner, "resourceType": kind, "externalId": bson.M{"$in": slices.Collect(maps.Keys(ids))}}, options.Find().SetProjection(bson.M{"externalId": 1, "internalId": 1}))
	if err != nil || len(rows) == 0 {
		return previous, exists, err
	}
	for _, row := range rows {
		previous[row.External] = row.Internal
	}
	key := map[string]string{"event": "sourceId", "asset": "assetId", "campaign": "_id"}[kind]
	found, err := store.Find[bson.M](ctx, db.Collection(kind+"s"), bson.M{"ownerUserId": owner, key: bson.M{"$in": slices.Collect(maps.Values(previous))}}, options.Find().SetProjection(bson.M{key: 1}))
	for _, row := range found {
		if id, ok := row[key].(string); ok {
			exists[id] = true
		}
	}
	return previous, exists, err
}

type CreateResource func(*SyncItem, string, *string) (string, int)

func Import(ctx context.Context, db *mongo.Database, owner, kind string, items []*SyncItem, images map[string]media.Upload, storage media.Storage, save CreateResource) (bson.M, int) {
	if len(items) == 0 || len(items) > base.MaxBatch || len(images) > base.MaxBatch {
		return nil, 400
	}
	ids := map[string]bool{}
	keys := make([]string, len(items))
	for i, item := range items {
		if item != nil {
			keys[i] = ItemID(input(item.ID))
			if syncID.MatchString(keys[i]) {
				ids[keys[i]] = true
			}
		}
	}
	for id := range images {
		if !ids[id] {
			return nil, 400
		}
	}
	previous, exists, err := previousImports(ctx, db, owner, kind, ids)
	if err != nil {
		return nil, 503
	}
	seen := map[string]bool{}
	results := make([]bson.M, len(items))
	for i, item := range items {
		id := keys[i]
		result := bson.M{"id": id, "externalId": nil, "result": "rejected", "error": nil}
		results[i] = result
		if reason := item.validate(kind, id, seen); reason != "" {
			result["error"] = reason
			continue
		}
		internal, ok := previous[id]
		if ok && exists[internal] {
			result["externalId"], result["result"] = internal, "existing"
			continue
		}
		if !ok {
			internal, err = allocate(ctx, db, owner, kind, id)
		}
		if err != nil || internal == "" {
			return nil, 503
		}
		var image *string
		if file, ok := images[id]; ok {
			stored, err := storage.StoreImageSet(ctx, owner, kind+"-"+internal, file, true)
			if err != nil {
				return nil, 503
			}
			if stored == nil {
				result["error"] = "image_upload_failed"
				continue
			}
			image = &stored.ImageURL
		}
		saved, code := save(item, internal, image)
		switch {
		case code == 200 && saved != "":
			result["externalId"], result["result"] = saved, "created"
		case code == 409 && kind == "campaign":
			err := db.Collection("campaigns").FindOne(ctx, bson.M{"_id": internal, "ownerUserId": owner}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
			if err != nil {
				return nil, 503
			}
			result["externalId"], result["result"] = internal, "existing"
		case code >= 500:
			return nil, code
		case code == 200 || kind == "campaign":
			result["error"] = "not_allowed_or_invalid"
		default:
			result["error"] = "create_failed"
		}
	}
	return bson.M{"items": results}, 200
}
