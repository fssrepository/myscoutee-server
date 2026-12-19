package service

import (
	"context"
	"errors"
	"slices"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
)

func PurgeOwnedEvents(ctx context.Context, p *accounts.PurgeContext) error {
	user := p.Job.UserID
	c := p.DB.Collection("events")
	events, err := store.Find[bson.M](ctx, c, bson.M{"$or": bson.A{bson.M{"ownerUserId": user}, bson.M{"creatorUserId": user}}}, options.Find().SetProjection(bson.M{"sourceId": 1, "imageUrl": 1}))
	if err != nil {
		return err
	}
	var ids bson.A
	var sources []string
	for _, event := range events {
		ids = append(ids, event["_id"])
		if id, ok := event["sourceId"].(string); ok {
			sources = append(sources, id)
		}
	}
	if err = p.RememberOwned(ctx, sources, nil); err != nil {
		return err
	}
	return DeleteOwnedEvents(ctx, p.DB, p.Storage, events, ids, p.Job.OwnedEventIDs)
}
func DeleteOwnedEvents(ctx context.Context, db *mongo.Database, storage media.Storage, events []bson.M, ids bson.A, sources []string) error {
	c := db.Collection("events")
	var err error
	for _, event := range events {
		ref, _ := event["imageUrl"].(string)
		if err = storage.Delete(ctx, ref); err != nil {
			return err
		}
	}
	if err = PurgeMemberships(ctx, db, "event", sources); err != nil {
		return err
	}
	if len(ids) > 0 {
		_, err = c.DeleteMany(ctx, bson.M{"_id": bson.M{"$in": ids}})
	}
	return err
}

func PurgeMemberships(ctx context.Context, db *mongo.Database, owner string, ids []string) error {
	if len(ids) == 0 {
		return nil
	}
	_, err := db.Collection("activityMembers").DeleteMany(ctx, bson.M{"ownerType": owner, "ownerId": bson.M{"$in": ids}})
	return err
}

func PurgeMember(ctx context.Context, db *mongo.Database, user string) error {
	if _, err := db.Collection("activityMembers").DeleteMany(ctx, bson.M{"ownerType": bson.M{"$in": bson.A{"event", "asset"}}, "userId": user}); err != nil {
		return err
	}
	return nil
}
func PurgeManagedAdmins(ctx context.Context, db *mongo.Database, user string) error {
	_, err := db.Collection("events").UpdateMany(ctx, bson.M{"admins": user}, bson.M{"$pull": bson.M{"admins": user}})
	return err
}

func cleanResources(row bson.M, user string, assets []string) bson.M {
	changes := bson.M{}
	for _, name := range []string{"supplyContributionEntriesByAssetId", "assetSettingsByType", "assetAssignmentIds"} {
		current, _ := row[name].(bson.M)
		if len(current) == 0 {
			continue
		}
		next := bson.M{}
		changed := false
		for group, entries := range current {
			if name == "assetSettingsByType" {
				byID, _ := entries.(bson.M)
				kept := bson.M{}
				for id, item := range byID {
					entry, _ := item.(bson.M)
					added, _ := entry["addedByUserId"].(string)
					if strings.TrimSpace(added) == user {
						changed = true
						continue
					}
					kept[id] = item
				}
				if len(kept) > 0 {
					next[group] = kept
				}
				continue
			}
			list, _ := entries.(bson.A)
			kept := bson.A{}
			for _, item := range list {
				if name == "assetAssignmentIds" {
					id, _ := item.(string)
					if slices.Contains(assets, strings.TrimSpace(id)) {
						changed = true
						continue
					}
				} else {
					entry, _ := item.(bson.M)
					author, _ := entry["userId"].(string)
					if entry == nil || strings.TrimSpace(author) == user {
						changed = true
						continue
					}
				}
				kept = append(kept, item)
			}
			if len(kept) > 0 {
				next[group] = kept
			}
		}
		if changed {
			changes[name] = next
		}
	}
	return changes
}

func PurgeActivityResources(ctx context.Context, db *mongo.Database, user string, eventIDs, assetIDs []string) error {
	c := db.Collection("activityResources")
	if err := store.DeleteByAnyField(ctx, db, "activityResources", user, "assetOwnerUserId", "createdUser", "updatedUser"); err != nil {
		return err
	}
	if len(eventIDs) > 0 {
		if _, err := c.DeleteMany(ctx, bson.M{"ownerId": bson.M{"$in": eventIDs}}); err != nil {
			return err
		}
	}
	conditions := bson.A{}
	projection := bson.M{}
	for _, name := range []string{"supplyContributionEntriesByAssetId", "assetSettingsByType", "assetAssignmentIds"} {
		conditions = append(conditions, bson.M{name: bson.M{"$exists": true}})
		projection[name] = 1
	}
	cursor, err := c.Find(ctx, bson.M{"$or": conditions}, options.Find().SetProjection(projection))
	if err != nil {
		return err
	}
	defer cursor.Close(ctx)
	for cursor.Next(ctx) {
		var row bson.M
		if err := cursor.Decode(&row); err != nil {
			return err
		}
		changes := cleanResources(row, user, assetIDs)
		if len(changes) == 0 {
			continue
		}
		// Compare only the fields being rewritten to avoid losing another member's changes.
		filter := bson.M{"_id": row["_id"]}
		for name := range changes {
			raw := cursor.Current.Lookup(name)
			filter[name] = raw
		}
		result, err := c.UpdateOne(ctx, filter, bson.M{"$set": changes})
		if err != nil {
			return err
		}
		if result.MatchedCount == 0 {
			return errors.New("activity resource changed during account purge")
		}
	}
	return cursor.Err()
}
