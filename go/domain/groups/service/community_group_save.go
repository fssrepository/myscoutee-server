package service

import (
	"context"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/mapper"
)

var profileFields = strings.Fields("profile.name profile.city profile.birthday profile.height profile.physique profile.languages profile.profession profile.experience.workplace profile.experience.school profile.horoscope profile.details.interest profile.details.drinking profile.details.smoking profile.details.workout profile.details.pets profile.details.familyPlans profile.details.children profile.details.loveStyle profile.details.communicationStyle profile.details.sexualOrientation profile.gender profile.details.religion profile.details.values")

func validGroup(q dto.Save) bool {
	if strings.TrimSpace(q.Name) == "" || utf8.RuneCountInString(q.Name) > 20 || util.Length(q.Description) > 4000 {
		return false
	}
	if !slices.Contains([]string{"friends", "work", "sport", "learning", "hobbies", "neighbourhood"}, q.Category) || !slices.Contains([]string{"public", "private", "invitation"}, q.Visibility) {
		return false
	}
	if q.GroupType != nil && !slices.Contains([]string{"dating", "work", "community"}, *q.GroupType) {
		return false
	}
	if q.Policy == nil || q.Policy.RequiredFields == nil {
		return false
	}
	for _, key := range q.Policy.RequiredFields {
		if !slices.Contains(profileFields, key) {
			return false
		}
	}
	return true
}

func Save(ctx context.Context, db *mongo.Database, profile bson.M, q dto.Save, moderate func(context.Context, *mongo.Database, bson.M) int) (bson.M, int) {
	account, status := Actor(ctx, db, profile)
	if status != 200 {
		return nil, status
	}
	if !validGroup(q) {
		return nil, 400
	}
	uid := text(account, "userId")
	id, kind := q.ID, "dating"
	create := strings.TrimSpace(id) == ""
	if create {
		id = util.UUID()
	} else {
		g, m, code := VisibleGroup(ctx, db, id, uid)
		if code != 200 {
			return nil, code
		}
		if g["lifecycleStatus"] == "under-review" || mapper.Bucket(m) != "hosting" {
			return nil, 403
		}
		if g["groupType"] == "work" || g["groupType"] == "community" {
			kind = text(g, "groupType")
		}
	}
	if q.GroupType != nil {
		kind = *q.GroupType
	}
	p := q.Policy
	required := util.DistinctIDs(p.RequiredFields)
	policies := []*shared.PolicyItem{}
	for _, v := range p.Policies {
		if v != nil {
			policies = append(policies, v)
		}
	}
	now := util.ISO(time.Now())
	g := bson.M{"name": strings.TrimSpace(q.Name), "description": strings.TrimSpace(q.Description), "category": q.Category, "visibility": q.Visibility, "hideMembers": q.HideMembers, "groupType": kind, "updatedAtIso": now,
		"policy": bson.M{"workspace": p.Workspace, "enabled": p.Enabled, "requiredFields": required, "policiesEnabled": p.PoliciesEnabled, "policies": policies}}
	if q.ImageURL != nil {
		g["imageUrl"] = *q.ImageURL
	}
	groups := db.Collection("communityGroups")
	if create {
		g["_id"], g["ownerUserId"], g["createdAtIso"], g["version"], g["pendingMembers"] = id, uid, now, int64(0), int64(0)
		if _, err := groups.InsertOne(ctx, g); err != nil {
			return nil, 503
		}
		if code := events.RegisterCommunityMember(ctx, db, newMember(g, uid, "Admin", "accepted", "", uid), nil); code != 200 {
			return nil, code
		}
	} else {
		update := bson.M{"$set": g, "$inc": bson.M{"version": int64(1)}}
		if q.ImageURL == nil {
			update["$unset"] = bson.M{"imageUrl": 1}
		}
		var saved bson.M
		err := groups.FindOneAndUpdate(ctx, bson.M{"_id": id, "version": q.Version}, update, options.FindOneAndUpdate().SetReturnDocument(options.After)).Decode(&saved)
		if err == mongo.ErrNoDocuments {
			return nil, 409
		}
		if err != nil {
			return nil, 503
		}
		g = saved
	}
	if p.Workspace && repository.ApplyPolicy(ctx, db, id, p.Enabled, required) != nil {
		return nil, 503
	}
	if code := moderate(ctx, db, g); code != 200 {
		return nil, code
	}
	return Read(ctx, db, bson.M{"accountUserId": uid}, dto.Query{}, id, false)
}
