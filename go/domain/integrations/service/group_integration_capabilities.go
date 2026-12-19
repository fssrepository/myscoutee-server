package service

import (
	"context"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"strings"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	integrations "github.com/fssrepository/myscoutee-base/server/go/domain/integrations/service"
)

func GroupCapabilities(ctx context.Context, db *mongo.Database, profile bson.M, read bool) ([]string, []bson.M, int) {
	id := mapper.Text(profile, "userId")
	account := mapper.Text(profile, "accountUserId")
	if account == "" {
		account = id
	}
	group := mapper.Text(profile, "workspaceGroupId")
	kind, status := GroupKind(ctx, db, group)
	if status != 200 {
		return nil, nil, status
	}
	groups := db.Collection("communityGroups")
	var ids []string
	err := db.Collection("activityMembers").Distinct(ctx, "ownerId", bson.M{"ownerType": "community", "userId": account, "status": "accepted", "role": "Admin"}).Decode(&ids)
	if err != nil {
		return nil, nil, 503
	}
	invites := []bson.M{}
	if len(ids) > 0 {
		keys := make([]store.MongoID, len(ids))
		for i, key := range ids {
			keys[i] = store.MongoID(key)
		}
		type scope struct {
			ID   store.MongoID `bson:"_id"`
			Name *string       `bson:"name"`
		}
		rows, err := store.Find[scope](ctx, groups, bson.M{"_id": bson.M{"$in": keys}}, options.Find().SetProjection(bson.M{"name": 1}))
		if err != nil {
			return nil, nil, 503
		}
		slices.SortFunc(rows, func(a, b scope) int { return strings.Compare(string(a.ID), string(b.ID)) })
		for _, row := range rows {
			invites = append(invites, bson.M{"id": string(row.ID), "name": row.Name})
		}
	}
	event, err := security.Allows(ctx, db, "event.create", id, id, "*", nil)
	if err != nil {
		return nil, nil, 503
	}
	asset := false
	if group == "" {
		asset, err = security.Allows(ctx, db, "asset.create", account, id, "*", nil)
		if err != nil {
			return nil, nil, 503
		}
	}
	return operations(kind, group == "", len(invites) > 0, event, asset, read), invites, 200
}

func operations(kind string, personal, invite, event, asset, read bool) []string {
	ops := []string{"event", "encounters", "inviteParticipants"}
	if event {
		ops = append(ops, "createEvents")
	}
	if asset && personal {
		ops = append(ops, "createAssets")
	}
	switch kind {
	case "work":
		ops = append(ops, "createCampaigns", "updateCampaign", "campaignAction")
	case "community":
		ops = append(ops, "saveCase", "caseAction", "saveAnnouncement", "announcementAction", "saveScheduledTask", "scheduledTaskAction", "serviceAction")
	}
	if invite {
		ops = append(ops, "inviteGroupParticipants")
	}
	if read {
		ops = append(ops, "listEvents", "eventDetails", "listGroups", "groupDetails")
		ops = append(ops, integrations.PersonalReadOperations()...)
		ops = append(ops, "listRatings")
		if personal {
			ops = append(ops, "listAssets", "assetDetails")
		}
		switch kind {
		case "work":
			ops = append(ops, "listCampaigns", "campaignDetails", "campaignHistory")
		case "community":
			ops = append(ops, "listServices", "serviceDetails", "listCases", "caseDetails", "listAnnouncements", "announcementDetails", "listScheduledTasks")
		}
	}
	return ops
}

func GroupKind(ctx context.Context, db *mongo.Database, group string) (string, int) {
	var space struct {
		Kind string `bson:"groupType"`
	}
	groups := db.Collection("communityGroups")
	if group != "" {
		err := groups.FindOne(ctx, bson.M{"_id": store.MongoID(group)}, options.FindOne().SetProjection(bson.M{"groupType": 1})).Decode(&space)
		if err == mongo.ErrNoDocuments {
			return "", 403
		}
		if err != nil {
			return "", 503
		}
	}
	return space.Kind, 200
}
