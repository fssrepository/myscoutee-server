package service

import (
	"context"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/api"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	profile "github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	"github.com/fssrepository/myscoutee-server/go/domain/community/dto"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func offeringStrings(values []*string, distinct bool) []string {
	if values == nil {
		return nil
	}
	out := make([]string, 0, len(values))
	for _, v := range values {
		if v == nil {
			return nil
		}
		if !distinct || !slices.Contains(out, *v) {
			out = append(out, *v)
		}
	}
	return out
}
func validOfferingSlots(q *dto.ServiceOffering, slots []*shared.EventSlotTemplate) bool {
	if slots == nil || len(slots) > 366 {
		return false
	}
	if q.SlotsEnabled {
		if q.StartAtISO == nil || q.EndAtISO == nil || len(slots) == 0 {
			return false
		}
		start, end := util.ParseExactInstant(*q.StartAtISO), util.ParseExactInstant(*q.EndAtISO)
		if start == nil || end == nil || !end.After(*start) {
			return false
		}
		a, b := util.ISO(*start), util.ISO(*end)
		q.StartAtISO, q.EndAtISO = &a, &b
	} else {
		q.StartAtISO, q.EndAtISO = nil, nil
	}
	q.SlotTemplates = make([]shared.EventSlotTemplate, 0, len(slots))
	seen := map[string]bool{}
	for _, slot := range slots {
		if slot == nil {
			return false
		}
		if q.SlotsEnabled {
			if slot.ID == nil || strings.TrimSpace(*slot.ID) == "" || seen[*slot.ID] || slot.StartAt == nil || util.ParseExactInstant(*slot.StartAt) == nil || len(slot.SubEventDefinitions) > 0 {
				return false
			}
			if date := slot.OverrideDate; date != nil && strings.TrimSpace(*date) != "" {
				if _, err := time.Parse(time.DateOnly, *date); err != nil {
					return false
				}
			}
			seen[*slot.ID] = true
		}
		q.SlotTemplates = append(q.SlotTemplates, *slot)
	}
	return true
}

func SaveOffering(ctx context.Context, db *mongo.Database, actor string, req dto.SaveOffering) (bson.M, int) {
	q := req.ServiceOffering
	if q.Title == nil || strings.TrimSpace(*q.Title) == "" || util.Length(strings.TrimSpace(*q.Title)) > 120 || q.Description == nil || util.Length(*q.Description) > 120 ||
		!slices.Contains([]string{"maintenance", "plumbing", "electrical", "cleaning", "renovation", "fitness", "education", "other"}, q.Category) ||
		len(req.ImageURLs) > 4 || len(req.Languages) > 20 || len(req.StaffAccountIDs) == 0 || len(req.StaffAccountIDs) > 100 || !validDistance(q.MaxDistanceKm) ||
		!slices.Contains([]string{"One-time", "Daily", "Weekly", "Bi-weekly", "Monthly", "Yearly"}, q.Frequency) || q.DurationMinutes < 5 || q.DurationMinutes > 1440 {
		return nil, 400
	}
	q.ImageURLs = offeringStrings(req.ImageURLs, false)
	q.Languages = offeringStrings(req.Languages, true)
	q.StaffAccountIDs = offeringStrings(req.StaffAccountIDs, true)
	if q.ImageURLs == nil || q.Languages == nil || q.StaffAccountIDs == nil || !validOfferingSlots(&q, req.SlotTemplates) {
		return nil, 400
	}
	filter := bson.M{"ownerType": "community", "ownerId": groups.BaseIDs[1], "status": "accepted", "userId": bson.M{"$in": q.StaffAccountIDs}}
	members, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), filter, options.Find().SetProjection(bson.M{"userId": 1}).SetLimit(100))
	if err != nil {
		return nil, 503
	}
	accepted := map[string]bool{}
	for _, m := range members {
		accepted[text(m, "userId")] = true
	}
	for _, id := range q.StaffAccountIDs {
		if !accepted[id] {
			return nil, 400
		}
	}
	creating := q.ID == nil
	q.UpdatedAtISO = util.ISO(time.Now().UTC())
	if creating {
		id := util.UUID()
		q.ID, q.Version, q.CreatedAtISO, q.Status = &id, nil, q.UpdatedAtISO, "draft"
	} else {
		old, status := visibleOffering(ctx, db, actor, *q.ID)
		if status != 200 {
			return nil, status
		}
		if old.OwnerAccountID != actor || old.Status == "trash" {
			return nil, 403
		}
		if old.Version == nil || q.Version == nil || *q.Version != *old.Version {
			return nil, 409
		}
		q.Status, q.CreatedAtISO = old.Status, old.CreatedAtISO
	}
	profiles, err := discoveryProfiles(ctx, db, []string{actor})
	if err != nil {
		return nil, 503
	}
	viewer := profiles[actor]
	if viewer == nil {
		return nil, 404
	}
	for _, ref := range q.ImageURLs {
		if !media.OwnedImageReference(ref, text(viewer, "userId")) {
			return nil, 400
		}
	}
	title, desc := strings.TrimSpace(*q.Title), strings.TrimSpace(*q.Description)
	source := ""
	if q.SourceLink != nil {
		source = strings.TrimSpace(*q.SourceLink)
	}
	q.OwnerAccountID, q.BaseGroupID = actor, groups.BaseIDs[1]
	q.Title, q.Description, q.SourceLink = &title, &desc, &source
	return writeOffering(ctx, db, actor, viewer, q, creating)
}
func OfferingAction(ctx context.Context, db *mongo.Database, actor, id, action string) (bson.M, int) {
	q, status := visibleOffering(ctx, db, actor, id)
	if status != 200 {
		return nil, status
	}
	if q.OwnerAccountID != actor {
		return nil, 403
	}
	switch {
	case action == "publish" && q.Status == "draft":
		q.Status = "published"
	case action == "unpublish" && q.Status == "published", action == "restore" && q.Status == "trash":
		q.Status = "draft"
	case action == "trash" && q.Status != "trash":
		q.Status = "trash"
	default:
		return nil, 400
	}
	profiles, err := discoveryProfiles(ctx, db, []string{actor})
	if err != nil {
		return nil, 503
	}
	if profiles[actor] == nil {
		return nil, 404
	}
	q.UpdatedAtISO = util.ISO(time.Now().UTC())
	return writeOffering(ctx, db, actor, profiles[actor], *q, false)
}
func writeOffering(ctx context.Context, db *mongo.Database, actor string, viewer bson.M, q dto.ServiceOffering, creating bool) (bson.M, int) {
	records := db.Collection(offerings)
	var err error
	if creating {
		q.Version = new(int64)
		_, err = records.InsertOne(ctx, q)
	} else {
		if q.Version == nil {
			return nil, 409
		}
		filter := bson.M{"_id": store.MongoID(*q.ID), "version": *q.Version, "ownerAccountId": actor, "baseGroupId": groups.BaseIDs[1]}
		next := *q.Version + 1
		q.Version = &next
		// Leave the stored BSON identifier untouched.
		doc := q
		doc.ID = nil
		var result *mongo.UpdateResult
		result, err = records.ReplaceOne(ctx, filter, doc)
		if err == nil && result.MatchedCount != 1 {
			return nil, 409
		}
	}
	if mongo.IsDuplicateKeyError(err) {
		return nil, 409
	}
	if err != nil {
		return nil, 503
	}
	return offeringItem(q, actor, viewer, profile.Distance(viewer, viewer), 0), 200
}
