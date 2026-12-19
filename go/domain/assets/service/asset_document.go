package service

import (
	"cmp"
	"context"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func ValidAssetType(kind string) bool {
	return kind == "Transport" || kind == "Accommodation" || kind == "Supplies"
}

func inputText(s *string) string {
	if s == nil {
		return ""
	}
	return strings.TrimSpace(*s)
}

func assetPolicies(rows []*shared.PolicyItem) bson.A {
	policies := bson.A{}
	for _, p := range rows {
		if p == nil {
			continue
		}
		id, title, description := inputText(p.ID), inputText(p.Title), inputText(p.Description)
		if id == "" && title == "" && description == "" {
			continue
		}
		if id == "" {
			id = util.UUID()
		}
		policies = append(policies, bson.M{"_id": id, "title": title, "description": description, "required": p.Required == nil || *p.Required})
	}
	return policies
}

func bookingDocument(b *shared.AssetRequestBooking) (bson.M, error) {
	if b == nil {
		return nil, nil
	}
	raw, err := shared.Document(b)
	if err != nil {
		return nil, err
	}
	booking := requestBooking(raw)
	normalized, err := shared.Document(booking)
	if err != nil {
		return nil, err
	}
	for key, value := range normalized {
		if value == nil {
			delete(normalized, key)
		}
	}
	if len(normalized) == 1 && len(booking.AcceptedPolicyIDs) == 0 {
		return nil, nil
	}
	return normalized, nil
}

func normalizedRequests(rows []*shared.AssetMemberRequest) (bson.A, error) {
	requests := make([]bson.M, 0, len(rows))
	for _, r := range rows {
		if r == nil || inputText(r.ID) == "" {
			continue
		}
		row := bson.M{"_id": inputText(r.ID), "userId": optional(inputText(r.UserID)), "name": strings.TrimSpace(r.Name), "initials": strings.TrimSpace(r.Initials),
			"gender": "man", "status": strings.TrimSpace(r.Status), "note": strings.TrimSpace(r.Note), "requestKind": requestKind(strings.TrimSpace(r.RequestKind)),
			"requestedAtIso": optional(inputText(r.RequestedAtISO))}
		if strings.TrimSpace(r.Gender) == "woman" {
			row["gender"] = "woman"
		}
		if deletedRequest(row) {
			row["status"] = "deleted"
		} else if row["status"] != "accepted" {
			row["status"] = "pending"
		}
		booking, err := bookingDocument(r.Booking)
		if err != nil {
			return nil, err
		}
		if booking != nil {
			row["booking"] = booking
		}
		requests = append(requests, row)
	}
	return deduplicateRequests(requests), nil
}

// Card writes preserve the editor-only fields of existing assets.
func assetDocument(ctx context.Context, db *mongo.Database, owner string, profile, current bson.M, q *dto.AssetWrite, full bool) (bson.M, error) {
	if q == nil || owner == "" {
		return nil, nil
	}
	id, kind := strings.TrimSpace(q.ID), strings.TrimSpace(q.Type)
	if id == "" || !ValidAssetType(kind) {
		return nil, nil
	}
	now := util.ISO(time.Now())
	capacity := max(1, q.CapacityTotal)
	quantity := int32(1)
	if q.Quantity != nil {
		quantity = max(0, *q.Quantity)
	} else if kind == "Supplies" {
		quantity = capacity
	}
	visibility := strings.TrimSpace(q.Visibility)
	if visibility != "Friends only" && visibility != "Invitation only" {
		visibility = "Public"
	}
	syncKey := text(current, "syncKey")
	if syncKey == "" {
		syncKey = "asset:" + id
	}
	requests, err := normalizedRequests(q.Requests)
	if err != nil {
		return nil, err
	}
	patch := bson.M{"assetId": id, "type": kind, "ownerUserId": owner, "workspaceGroupId": optional(text(profile, "workspaceGroupId")), "syncKey": syncKey,
		"title": strings.TrimSpace(q.Title), "subtitle": strings.TrimSpace(q.Subtitle), "category": strings.TrimSpace(q.Category), "city": strings.TrimSpace(q.City),
		"capacityTotal": capacity, "quantity": quantity, "imageUrl": strings.TrimSpace(q.ImageURL), "visibility": visibility, "requests": requests,
		"createdDate": cmp.Or(text(current, "createdDate"), now), "createdUser": text(current, "createdUser"), "updatedUser": owner, "updatedDate": now}
	if current == nil {
		patch["status"] = "A"
		patch["createdUser"] = owner
	}
	if full {
		patch["details"] = strings.TrimSpace(q.Details)
		patch["sourceLink"] = strings.TrimSpace(q.SourceLink)
		patch["routes"] = util.DistinctIDs(q.Routes)
		patch["policiesEnabled"] = q.PoliciesEnabled
		patch["policies"] = assetPolicies(q.Policies)
		patch["pricing"] = nil
		if q.Pricing != nil {
			patch["pricing"], err = shared.Document(q.Pricing)
			if err != nil {
				return nil, err
			}
		}
	} else if current == nil {
		patch["details"] = strings.TrimSpace(q.Description)
		patch["sourceLink"] = ""
		patch["routes"] = bson.A{}
		patch["policiesEnabled"] = q.PoliciesEnabled
		patch["policies"] = bson.A{}
	} else {
		patch["details"] = text(current, "details")
		patch["sourceLink"] = text(current, "sourceLink")
		patch["routes"] = util.DistinctIDs(accounts.ProfileStrings(current["routes"]))
		patch["policiesEnabled"] = current["policiesEnabled"] == true
	}
	return patch, scoreAssetPatch(ctx, db, current, patch, profile)
}

func persistAsset(ctx context.Context, db *mongo.Database, current, patch bson.M) (bson.M, int) {
	if current == nil {
		patch["_id"] = bson.NewObjectID()
		patch["version"] = int64(0)
		if _, err := db.Collection("assets").InsertOne(ctx, patch); err != nil {
			if mongo.IsDuplicateKeyError(err) {
				return nil, 409
			}
			return nil, 503
		}
		return patch, 200
	}
	next, err := updateAssetSnapshot(ctx, db, current, patch)
	if err != nil {
		return nil, 503
	}
	if next == nil {
		return nil, 409
	}
	return next, 200
}
