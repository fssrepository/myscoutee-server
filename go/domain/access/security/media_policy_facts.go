package security

import (
	"context"
	"errors"
	"slices"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	policy "github.com/fssrepository/myscoutee-base/server/go/domain/access/security/media"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/media/api"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
)

// Media sessions identify the account even when the upload belongs to its
// selected workspace profile. Only saved profile images inherit this access.
func workspaceProfileImage(u bson.M, urls []string, lookup func(string, string) (bson.M, int)) (bool, error) {
	viewer, group := mapper.Text(u, "userId"), mapper.Text(u, "activeWorkspaceGroupId")
	if viewer == "" || group == "" || len(urls) == 0 {
		return false, nil
	}
	image := api.ManagedImageSetGroupKey(urls[0])
	if !strings.HasPrefix(image, "private/images/group-") {
		return false, nil
	}
	profile, status := lookup(viewer, group)
	if status >= 500 {
		return false, errors.New("workspace profile lookup failed")
	}
	if status != 0 || !api.OwnedImageReference(urls[0], mapper.Text(profile, "userId")) {
		return false, nil
	}
	images, _ := profile["images"].(bson.A)
	return slices.ContainsFunc(images, func(value any) bool {
		ref, ok := value.(string)
		return ok && slices.Contains(urls, ref)
	}), nil
}

func ResourceMedia(ctx context.Context, db *mongo.Database, u bson.M, urls []string) (bool, bool, error) {
	owned, err := workspaceProfileImage(u, urls, func(account, group string) (bson.M, int) {
		_, _, profile, status := repository.Workspace(ctx, db, account, group)
		return profile, status
	})
	if owned || err != nil {
		return owned, owned, err
	}
	viewer := mapper.Text(u, "userId")
	account, ok := u["accountUserId"].(string)
	if !ok {
		account = viewer
	}
	find := func(collection string, filter bson.M, fields ...string) (bson.M, error) {
		projection := bson.M{}
		for _, field := range fields {
			projection[field] = 1
		}
		row, err := store.One[bson.M](db.Collection(collection).FindOne(ctx, filter, options.FindOne().SetProjection(projection)))
		if row == nil {
			return nil, err
		}
		return *row, err
	}
	member := func(group string) (bson.M, error) {
		return find("activityMembers", bson.M{"ownerType": "community", "ownerId": group, "userId": account, "status": "accepted"}, "role")
	}
	refs := bson.M{"$in": urls}
	item, err := find("communityAnnouncements", bson.M{"attachments.url": refs}, "communityId", "status")
	if err != nil {
		return false, false, err
	}
	if item != nil {
		id := mapper.Text(item, "communityId")
		group, err := find("communityGroups", bson.M{"_id": id}, "lifecycleStatus")
		if err != nil || group == nil || group["lifecycleStatus"] == "deleted" || group["lifecycleStatus"] == "under-review" {
			return true, false, err
		}
		m, err := member(id)
		return true, m != nil && (item["status"] == "published" || m["role"] == "Admin"), err
	}
	item, err = find("campaigns", bson.M{"$or": bson.A{bson.M{"imageUrls": refs}, bson.M{"attachments.url": refs}}}, "workspaceGroupId", "status")
	if err != nil {
		return false, false, err
	}
	if item != nil {
		return true, item["status"] == "published" && mapper.Text(u, "workspaceGroupId") == mapper.Text(item, "workspaceGroupId"), nil
	}
	item, err = find("serviceOfferings", bson.M{"imageUrls": refs}, "baseGroupId", "status")
	if err != nil {
		return false, false, err
	}
	if item != nil {
		if item["status"] != "published" {
			return true, false, nil
		}
		m, err := member(mapper.Text(item, "baseGroupId"))
		return true, m != nil, err
	}
	moderate := func(row bson.M) bool { return row["moderationStatus"] != nil && service.IsAdmin(u) }
	active := func(row bson.M) bool { return row["status"] == "A" || row["status"] == "active" }
	item, err = find("assets", bson.M{"imageUrl": refs}, "moderationStatus", "ownerUserId", "visibility", "status")
	if err != nil {
		return false, false, err
	}
	if item != nil {
		if moderate(item) {
			return true, true, nil
		}
		if !active(item) {
			return true, false, nil
		}
		ok, err := policy.Visible(ctx, db, mapper.Text(item, "visibility"), mapper.Text(item, "ownerUserId"), viewer)
		return true, ok, err
	}
	item, err = find("events", bson.M{"$or": bson.A{bson.M{"imageUrl": refs}, bson.M{"imageUrls": refs}}}, "creatorUserId", "organizerUserId", "admins", "acceptedMemberUserIds", "invitedMemberUserIds", "pendingRequestMemberUserIds", "moderationStatus", "visibility", "status")
	if err != nil {
		return false, false, err
	}
	if item != nil {
		if moderate(item) || item["creatorUserId"] == viewer || item["organizerUserId"] == viewer {
			return true, true, nil
		}
		for _, k := range []string{"admins", "acceptedMemberUserIds", "invitedMemberUserIds", "pendingRequestMemberUserIds"} {
			if ids, ok := item[k].(bson.A); ok && slices.Contains(ids, any(viewer)) {
				return true, true, nil
			}
		}
		if !active(item) {
			return true, false, nil
		}
		ok, err := policy.Visible(ctx, db, mapper.Text(item, "visibility"), mapper.Text(item, "creatorUserId"), viewer)
		return true, ok, err
	}
	item, err = find("photoFeedPosts", bson.M{"imageUrls": refs, "deleted": bson.M{"$ne": true}}, "moderationStatus")
	if err != nil {
		return false, false, err
	}
	if item != nil && (item["moderationStatus"] == "accepted" || moderate(item)) {
		return true, true, nil
	}
	return false, false, nil
}
