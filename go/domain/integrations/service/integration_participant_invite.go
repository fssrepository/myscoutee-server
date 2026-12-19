package service

import (
	"context"
	"strings"
	"time"
	"unicode/utf16"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	base "github.com/fssrepository/myscoutee-base/server/go/domain/integrations/service"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
)

const participantInvites = "integrationParticipantInvites"

func EnsureInviteIndexes(ctx context.Context, db *mongo.Database) error {
	_, err := db.Collection(participantInvites).Indexes().CreateOne(ctx, mongo.IndexModel{Keys: bson.D{{Key: "tokenHash", Value: 1}}, Options: options.Index().SetName("tokenHash").SetUnique(true)})
	if err != nil {
		return err
	}
	for _, kind := range []string{"external", "internal"} {
		_, err = db.Collection(externalIDs).Indexes().CreateOne(ctx, mongo.IndexModel{Keys: bson.D{{Key: "ownerUserId", Value: 1}, {Key: "resourceType", Value: 1}, {Key: kind + "Id", Value: 1}}, Options: options.Index().SetName("integration_external_id_owner_resource_" + kind).SetUnique(true)})
		if err != nil {
			return err
		}
	}
	return nil
}
func inviteDigest(value string) string {
	return strings.TrimPrefix(crypto.SHA256([]byte(value)), "sha256:")
}
func invitationURL(ctx context.Context, db *mongo.Database, owner, kind, id string) (string, string, error) {
	code, err := payments.AffiliateCode(ctx, db, owner)
	if err != nil {
		return "", "", err
	}
	endpoint, err := base.ResolveEndpoint(ctx, db)
	if err != nil {
		return "", "", err
	}
	group := id
	if kind != "community" {
		var user bson.M
		err = db.Collection("users").FindOne(ctx, bson.M{"userId": owner}, options.FindOne().SetProjection(bson.M{"workspaceGroupId": 1})).Decode(&user)
		if err != nil && err != mongo.ErrNoDocuments {
			return "", "", err
		}
		group = mapper.Text(user, "workspaceGroupId")
	}
	mode := "dating"
	if group != "" {
		var g bson.M
		err = db.Collection("communityGroups").FindOne(ctx, bson.M{"_id": group}, options.FindOne().SetProjection(bson.M{"groupType": 1})).Decode(&g)
		if err != nil && err != mongo.ErrNoDocuments {
			return "", "", err
		}
		if k := mapper.Text(g, "groupType"); k == "work" || k == "community" {
			mode = k
		}
	}
	return endpoint.Origin + "/game?affiliate=" + code, mode, nil
}

func CreateParticipantInvites(ctx context.Context, db *mongo.Database, profile bson.M, owner, kind, id string, participants []string) (bson.M, int) {
	prefix := owner + "\n"
	if kind == "community" {
		actor, status := groups.Actor(ctx, db, profile)
		if status != 200 {
			return nil, status
		}
		if status = groups.RequireAdmin(ctx, db, actor, id); status != 200 {
			return nil, status
		}
		prefix += "community\n"
	} else {
		err := db.Collection("events").FindOne(ctx, ownedEvent(owner, id), options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
		if err == mongo.ErrNoDocuments {
			return nil, 404
		}
		if err != nil {
			return nil, 503
		}
		ok, err := access.EventMemberAllowed(ctx, db, "event.member.invite", id, profile)
		if err != nil {
			return nil, 503
		}
		if !ok {
			return nil, 403
		}
	}
	if len(participants) == 0 || len(participants) > 1000 {
		return nil, 400
	}
	keys := []string{}
	seen := map[string]bool{}
	writes := []mongo.WriteModel{}
	now := util.ISO(time.Now())
	for _, value := range participants {
		participant := strings.TrimSpace(value)
		if participant == "" || len(utf16.Encode([]rune(participant))) > 200 || seen[participant] {
			return nil, 400
		}
		seen[participant] = true
		key := inviteDigest(prefix + id + "\n" + participant)
		keys = append(keys, key)
		token := base.RandomValue("")
		doc := bson.M{"ownerUserId": owner, "eventId": id, "ownerType": kind, "participantId": participant, "token": token, "tokenHash": inviteDigest(token), "createdAtIso": now}
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(bson.M{"_id": key}).SetUpdate(bson.M{"$setOnInsert": doc}).SetUpsert(true))
	}
	c := db.Collection(participantInvites)
	if _, err := c.BulkWrite(ctx, writes, options.BulkWrite().SetOrdered(false)); err != nil {
		return nil, 503
	}
	rows, err := store.Find[bson.M](ctx, c, bson.M{"_id": bson.M{"$in": keys}})
	if err != nil || len(rows) != len(keys) {
		return nil, 503
	}
	byID := map[string]bson.M{}
	for _, row := range rows {
		byID[mapper.Text(row, "_id")] = row
	}
	url, mode, err := invitationURL(ctx, db, owner, kind, id)
	if err != nil {
		return nil, 503
	}
	items := []bson.M{}
	for _, key := range keys {
		row := byID[key]
		items = append(items, bson.M{"id": row["participantId"], "inviteUrl": url + "&mode=" + mode + "&partnerInvite=" + mapper.Text(row, "token"), "claimed": row["claimedUserId"] != nil})
	}
	return bson.M{"items": items}, 200
}

func ExternalLink(ctx context.Context, db *mongo.Database, user bson.M, kind, id string) (bson.M, int) {
	owner := mapper.Text(user, "userId")
	switch kind {
	case "community":
		account, status := groups.Actor(ctx, db, user)
		if status != 200 {
			return nil, status
		}
		if status = groups.RequireAdmin(ctx, db, account, id); status != 200 {
			return nil, status
		}
		owner = mapper.Text(account, "userId")
	case "event":
		event, err := events.VisibleDetail(ctx, db, user, id)
		if err != nil {
			return nil, 503
		}
		if event == nil {
			return nil, 404
		}
	default:
		return nil, 400
	}
	key := inviteDigest(owner + "\nshared-invite\n" + kind + "\n" + id)
	token := base.RandomValue("")
	filter := bson.M{"_id": key}
	c := db.Collection(participantInvites)
	row := bson.M{"ownerUserId": owner, "ownerType": kind, "eventId": id, "reusable": true, "token": token, "tokenHash": inviteDigest(token), "createdAtIso": util.ISO(time.Now())}
	var stored bson.M
	err := c.FindOneAndUpdate(ctx, filter, bson.M{"$setOnInsert": row}, options.FindOneAndUpdate().SetUpsert(true).SetReturnDocument(options.After)).Decode(&stored)
	if mongo.IsDuplicateKeyError(err) {
		err = c.FindOne(ctx, filter).Decode(&stored)
	}
	if err != nil {
		return nil, 503
	}
	url, mode, err := invitationURL(ctx, db, owner, kind, id)
	if err != nil {
		return nil, 503
	}
	return bson.M{"url": url + "&partnerInvite=" + mapper.Text(stored, "token") + "&mode=" + mode}, 200
}
