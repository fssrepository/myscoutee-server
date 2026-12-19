package service

import (
	"context"
	"errors"
	"fmt"
	"log"
	"slices"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	"github.com/fssrepository/myscoutee-base/server/go/domain/integrations/document"
	"github.com/fssrepository/myscoutee-base/server/go/domain/integrations/repository"
	integrations "github.com/fssrepository/myscoutee-base/server/go/domain/integrations/service"
)

const mcpSubscriptions = document.MCPEventSubscriptionCollection

// Subscription changes and saves use the same stream so a subscription that
// precedes a save is visible even if both arrive in the same Mongo batch.
func WatchResourceChanges(ctx context.Context, stream *changes.Changes, db *mongo.Database) {
	queue := stream.Documents([]string{"events", "assets", "activityMembers", webhookSubscriptions, mcpSubscriptions}, []string{"ownerUserId", "creatorUserId", "admins", "sourceId", "assetId", "title", "status", "startAtIso", "endAtIso", "sourceLink", "mode", "mingleConfiguration", "acceptedMembers", "pendingMembers", "type", "capacityTotal", "quantity", "ownerId", "ownerType", "userId", "role", "actionAtIso", "enabled", "eventTypes", "name", "expiresAt", "resourceId"})
	go func() {
		var targets changeTargets
		for {
			select {
			case <-ctx.Done():
				return
			case entry := <-queue:
				switch entry.Collection {
				case "", webhookSubscriptions, mcpSubscriptions:
					targets = nil
					continue
				}
				if entry.Operation != "insert" && entry.Operation != "replace" && entry.Operation != "update" {
					continue
				}
				if targets == nil {
					var err error
					targets, err = loadTargets(ctx, db)
					if err != nil {
						log.Print("Integration subscription lookup failed")
						continue
					}
				}
				if len(targets) > 0 {
					if err := targets.publish(ctx, db, entry); err != nil && ctx.Err() == nil {
						log.Print("Integration resource change could not be queued")
					}
				}
			}
		}
	}()
}

type changeTargets map[string]map[string]bool

func loadTargets(ctx context.Context, db *mongo.Database) (changeTargets, error) {
	targets := changeTargets{}
	add := func(name, owner string) {
		if owner == "" || name != integrations.EventChanged && name != integrations.AssetChanged {
			return
		}
		if targets[name] == nil {
			targets[name] = map[string]bool{}
		}
		targets[name][owner] = true
	}
	names := bson.M{"$in": bson.A{integrations.EventChanged, integrations.AssetChanged}}
	var subs []struct {
		Owner string   `bson:"ownerUserId"`
		Types []string `bson:"eventTypes"`
	}
	c, err := db.Collection(webhookSubscriptions).Find(ctx, bson.M{"enabled": true, "eventTypes": names}, options.Find().SetProjection(bson.M{"ownerUserId": 1, "eventTypes": 1}))
	if err != nil {
		return nil, err
	}
	if err = c.All(ctx, &subs); err != nil {
		return nil, err
	}
	for _, sub := range subs {
		for _, name := range sub.Types {
			add(name, sub.Owner)
		}
	}
	rows, err := store.Find[bson.M](ctx, db.Collection(mcpSubscriptions), bson.M{"enabled": true, "expiresAt": bson.M{"$gt": time.Now()}, "name": names}, options.Find().SetProjection(bson.M{"ownerUserId": 1, "name": 1}))
	if err != nil {
		return nil, err
	}
	for _, row := range rows {
		add(mapper.Text(row, "name"), mapper.Text(row, "ownerUserId"))
	}
	return targets, nil
}

func participantChange(ctx context.Context, db *mongo.Database, member bson.M) (bson.M, error) {
	nullable := func(key string) any { return mapper.Nullable(mapper.Text(member, key)) }
	change := bson.M{"kind": "participant", "status": nullable("status"), "role": nullable("role"), "actionAt": nullable("actionAtIso")}
	uid := mapper.Text(member, "userId")
	if uid == "" {
		return change, nil
	}
	var user bson.M
	err := db.Collection("users").FindOne(ctx, bson.M{"userId": uid}, options.FindOne().SetProjection(bson.M{"_id": 0, "name": 1, "age": 1, "gender": 1, "images": bson.M{"$slice": 1}})).Decode(&user)
	if errors.Is(err, mongo.ErrNoDocuments) {
		return change, nil
	}
	if err != nil {
		return nil, err
	}
	var image any
	if photos, ok := user["images"].(bson.A); ok && len(photos) > 0 {
		if v, ok := photos[0].(string); ok {
			image = mapper.Nullable(v)
		}
	}
	change["participant"] = bson.M{"name": mapper.Nullable(mapper.Text(user, "name")), "age": user["age"], "gender": mapper.Nullable(mapper.Text(user, "gender")), "profileImage": image}
	return change, nil
}

func (targets changeTargets) publish(ctx context.Context, db *mongo.Database, entry changes.DocumentChange) error {
	query := bson.M{"_id": entry.ID}
	collection := entry.Collection
	var member bson.M
	if collection == "activityMembers" {
		member = entry.Snapshot
		if member == nil {
			err := db.Collection(collection).FindOne(ctx, query, options.FindOne().SetProjection(bson.M{"ownerType": 1, "ownerId": 1, "userId": 1, "status": 1, "role": 1, "actionAtIso": 1})).Decode(&member)
			if errors.Is(err, mongo.ErrNoDocuments) {
				return nil
			}
			if err != nil {
				return err
			}
		}
		id := mapper.Text(member, "ownerId")
		if id == "" {
			return nil
		}
		switch member["ownerType"] {
		case "event":
			collection, query = "events", bson.M{"sourceId": id}
		case "asset":
			collection, query = "assets", bson.M{"assetId": id}
		default:
			return nil
		}
	}
	name, kind, identity := integrations.EventChanged, "event", "sourceId"
	projection := bson.M{"sourceId": 1, "ownerUserId": 1, "title": 1, "status": 1, "startAtIso": 1, "endAtIso": 1, "sourceLink": 1, "mode": 1, "mingleConfiguration": 1, "acceptedMembers": 1, "pendingMembers": 1}
	opt := options.Find()
	if collection == "assets" {
		name, kind, identity = integrations.AssetChanged, "asset", "assetId"
		projection = bson.M{"assetId": 1, "ownerUserId": 1, "title": 1, "type": 1, "status": 1, "capacityTotal": 1, "quantity": 1}
		opt.SetLimit(1)
	} else if collection == "events" {
		query["$expr"] = bson.M{"$or": bson.A{bson.M{"$eq": bson.A{"$ownerUserId", "$creatorUserId"}}, bson.M{"$in": bson.A{"$ownerUserId", bson.M{"$ifNull": bson.A{"$admins", bson.A{}}}}}}}
	} else {
		return nil
	}
	if len(targets[name]) == 0 {
		return nil
	}
	var rows []bson.M
	if saved := entry.Snapshot; saved != nil && member == nil {
		owner := mapper.Text(saved, "ownerUserId")
		if collection == "events" && owner != mapper.Text(saved, "creatorUserId") && !slices.Contains(accounts.ProfileStrings(saved["admins"]), owner) {
			return nil
		}
		rows = []bson.M{saved}
	} else {
		// Participant events still resolve the resource owner. Delta updates have no save image.
		var err error
		rows, err = store.Find[bson.M](ctx, db.Collection(collection), query, opt.SetProjection(projection))
		if err != nil {
			return err
		}
	}
	seen := map[string]bool{}
	var change bson.M
	for _, row := range rows {
		owner := mapper.Text(row, "ownerUserId")
		id := util.FirstNonBlank(mapper.Text(row, identity), mapper.Text(row, "_id"))
		if id == "" || !targets[name][owner] || seen[owner] {
			continue
		}
		seen[owner] = true
		audience, err := activeSubscriptions(ctx, db, owner, name)
		if err != nil {
			return err
		}
		if len(audience.subscriptions) == 0 {
			has, err := repository.HasSubscription(ctx, db, owner, name, time.Now())
			if err != nil {
				return err
			}
			if !has {
				continue
			}
		}
		resource, err := mappedResource(ctx, db, owner, kind, id, row)
		if err != nil {
			return err
		}
		resource["title"] = mapper.Nullable(mapper.Text(row, "title"))
		number := func(key string) any {
			if row[key] == nil {
				return 0
			}
			return row[key]
		}
		if kind == "event" {
			resource["startAt"] = mapper.Nullable(mapper.Text(row, "startAtIso"))
			resource["endAt"] = mapper.Nullable(mapper.Text(row, "endAtIso"))
			resource["sourceLink"] = mapper.Nullable(mapper.Text(row, "sourceLink"))
			resource["acceptedParticipants"], resource["pendingParticipants"] = number("acceptedMembers"), number("pendingMembers")
		} else {
			resource["type"] = mapper.Nullable(mapper.Text(row, "type"))
			resource["capacityTotal"], resource["quantity"] = number("capacityTotal"), number("quantity")
		}
		if member != nil {
			if change == nil {
				change, err = participantChange(ctx, db, member)
				if err != nil {
					return err
				}
			}
			resource["change"] = change
		}
		docID, _ := entry.ID.StringValueOK()
		if oid, ok := entry.ID.ObjectIDOK(); ok {
			docID = oid.Hex()
		}
		key := fmt.Sprintf("%d:%d:%s:%s:%s", entry.Timestamp.T, entry.Timestamp.I, entry.Collection, docID, id)
		if err = audience.enqueue(ctx, kind, id, resource, &key, true); err != nil {
			return err
		}
	}
	return nil
}
