package service

import (
	"cmp"
	"context"
	"maps"
	"math"
	"strings"
	"sync"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/affinity/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type rateKey struct{ owner, mode, first, second, campaign string }

func naturalKey(r bson.M) rateKey {
	return rateKey{field(r, "ownerUserId"), field(r, "mode"), field(r, "relatedUserId"), field(r, "secondaryRelatedUserId"), field(r, "campaignId")}
}
func inputKey(q dto.UserRateRecord) rateKey {
	a, b := rateText(q.FromUserID), rateText(q.ToUserID)
	k := rateKey{rateText(q.OwnerUserID), strings.ToLower(rateText(q.Mode)), a, b, rateText(q.CampaignID)}
	if k.mode == "single" {
		k.owner = cmp.Or(k.owner, a)
		switch k.owner {
		case a:
			k.first = b
		case b:
			k.first = a
		default:
			return rateKey{}
		}
		k.second = ""
	}
	return k
}
func (k rateKey) valid() bool {
	if k.owner == "" || k.first == "" {
		return false
	}
	return k.mode == "single" && k.owner != k.first || k.mode == "pair" && k.second != "" && k.first != k.second
}

type rateBatch struct {
	evidence                 []bson.M
	actor                    string
	users, campaigns, bySync map[string]bson.M
	byKey                    map[rateKey]bson.M
}

func loadBatch(ctx context.Context, db *mongo.Database, viewer bson.M, rates []dto.UserRateRecord) (rateBatch, error) {
	actor := field(viewer, "userId")
	batch := rateBatch{actor: actor, campaigns: map[string]bson.M{}, bySync: map[string]bson.M{}, byKey: map[rateKey]bson.M{}}
	users, keys := []string{actor}, []string{}
	ids := []store.MongoID{}
	for _, q := range rates {
		users = append(users, rateText(q.FromUserID), rateText(q.ToUserID))
		keys = append(keys, cmp.Or(rateText(q.ID), rateText(q.DisplayID)))
		if id := rateText(q.CampaignID); id != "" {
			ids = append(ids, store.MongoID(id))
		}
	}
	profiles, err := loadRateUsers(ctx, db, util.DistinctIDs(users), true)
	if err != nil {
		return batch, err
	}
	maps.DeleteFunc(profiles, func(_ string, u bson.M) bool { return u["workspaceGroupId"] != viewer["workspaceGroupId"] })
	batch.users = profiles
	if len(ids) > 0 {
		campaigns, err := store.Find[bson.M](ctx, db.Collection("campaigns"), bson.M{"_id": bson.M{"$in": ids}, "workspaceGroupId": viewer["workspaceGroupId"], "status": "published"}, options.Find().SetProjection(bson.M{"ownerUserId": 1}))
		if err != nil {
			return batch, err
		}
		for _, campaign := range campaigns {
			batch.campaigns[rateID(campaign)] = campaign
		}
	}
	records, err := rawRates(ctx, db, util.DistinctIDs(users), util.DistinctIDs(keys))
	batch.evidence = records
	for _, r := range records {
		batch.bySync[field(r, "syncKey")] = r
		if field(r, "ownerUserId") == actor {
			batch.byKey[naturalKey(r)] = r
		}
	}
	return batch, err
}

func (b rateBatch) normalize(q dto.UserRateRecord, k rateKey, key, now string) (bson.M, float64) {
	if key == "" || !k.valid() || k.owner != b.actor || b.users[k.owner] == nil || b.users[k.first] == nil || k.second != "" && b.users[k.second] == nil {
		return nil, 0
	}
	if k.campaign != "" {
		owner := field(b.campaigns[k.campaign], "ownerUserId")
		if k.mode != "single" || owner != k.owner && owner != k.first {
			return nil, 0
		}
	}
	score := func(v *float64) float64 {
		if v == nil {
			return 0
		}
		return rateScore(*v)
	}
	given, received := score(q.ScoreGiven), score(q.ScoreReceived)
	if given == 0 {
		given = score(q.Rate)
	}
	var snapshot bson.M
	if q.RatingSnapshot != nil {
		raw, err := shared.Document(q.RatingSnapshot)
		if err != nil || !validRatingSnapshot(raw, given) || k.campaign != "" && field(raw, "profileType") != "campaign" {
			return nil, 0
		}
		snapshot = bson.M{"version": 1, "criteria": raw["criteria"], "profileType": raw["profileType"], "average": number(raw["average"], 0)}
	}
	syncRow, existing := b.bySync[key], b.byKey[k]
	if syncRow != nil && field(syncRow, "campaignId") != k.campaign {
		return nil, 0
	}
	if existing == nil {
		existing = syncRow
		// A shared single rating can change orientation. Unrelated owners cannot be replaced by reusing their key.
		if existing != nil && field(existing, "ownerUserId") != k.owner && !(k.mode == "single" && field(existing, "mode") == "single" && field(existing, "ownerUserId") == k.first && field(existing, "relatedUserId") == k.owner) {
			return nil, 0
		}
	} else if syncRow != nil && rateID(syncRow) != rateID(existing) {
		key = field(existing, "syncKey")
	}
	direction := strings.ToLower(rateText(q.DisplayDirection))
	row := maps.Clone(existing)
	if row == nil {
		creator := k.owner
		if direction == "received" || direction == "mutual" {
			creator = k.first
			if creator == k.owner {
				creator = k.second
			}
		}
		row = bson.M{"_id": bson.NewObjectID(), "createdUser": creator, "createdDate": util.FirstNonBlank(rateText(q.CreatedAtISO), rateText(q.HappenedAtISO), rateText(q.UpdatedAtISO), now)}
	}
	if row["met"] == true && k.mode == "single" {
		fieldName := "scoreReceived"
		if field(row, "ownerUserId") != k.owner {
			fieldName = "scoreGiven"
		}
		if row[fieldName] != nil {
			received = rateScore(row[fieldName])
		}
	}
	previous := rateScore(row["scoreGiven"])
	row["syncKey"], row["mode"], row["ownerUserId"], row["relatedUserId"] = key, k.mode, k.owner, k.first
	row["createdDate"] = cmp.Or(field(row, "createdDate"), now)
	row["updatedUser"], row["updatedDate"] = b.actor, cmp.Or(rateText(q.UpdatedAtISO), now)
	row["scoreGiven"], row["scoreReceived"], row["met"] = given, received, row["met"] == true || direction == "met"
	for _, name := range []string{"campaignId", "secondaryRelatedUserId", "socialContext", "bridgeUserId", "bridgeCount", "ownerLocation"} {
		delete(row, name)
	}
	if k.second != "" {
		row["secondaryRelatedUserId"] = k.second
	}
	if k.campaign != "" {
		row["campaignId"] = k.campaign
	}
	coords := object(b.users[k.owner]["locationCoordinates"])
	lat, lon := number(coords["latitude"], math.NaN()), number(coords["longitude"], math.NaN())
	if !math.IsNaN(lat) && !math.IsNaN(lon) {
		row["ownerLocation"] = bson.M{"latitude": lat, "longitude": lon}
	}
	if q.DistanceMetersExact != nil {
		row["distanceMetersExact"] = max(0, *q.DistanceMetersExact)
	}
	if row["met"] == true {
		if name := rateText(q.EventName); name != "" {
			row["eventName"] = name
		}
	} else {
		delete(row, "eventName")
	}
	context := rateText(q.SocialContext)
	if k.mode == "single" && context == "friends-in-common" {
		row["socialContext"] = context
		if bridge := rateText(q.BridgeUserID); bridge != "" && bridge != k.owner && bridge != k.first {
			row["bridgeUserId"] = bridge
		}
		if q.BridgeCount != nil {
			row["bridgeCount"] = max(1, *q.BridgeCount)
		}
	} else if k.mode == "pair" && context == "separated-friends" {
		row["socialContext"] = context
	}
	details := maps.Clone(object(row["ratingSnapshots"]))
	if details == nil {
		details = bson.M{}
	}
	if snapshot == nil {
		delete(details, k.owner)
	} else {
		details[k.owner] = snapshot
	}
	row["ratingSnapshots"] = details
	return row, previous
}

var ratingWrite sync.Mutex

type RefreshViewers func(context.Context, *mongo.Database, []string) error

func SyncRates(ctx context.Context, outbox jobs.Outbox, viewer bson.M, request dto.UserRatesSyncRequest, refresh RefreshViewers) (dto.UserRatesSyncResponse, int64, error) {
	result := dto.UserRatesSyncResponse{SyncedRateIDs: []string{}, FailedRateIDs: []string{}}
	if len(request.Rates) == 0 {
		return result, 0, nil
	}
	ratingWrite.Lock()
	unlock := sync.OnceFunc(ratingWrite.Unlock)
	defer unlock()
	batch, err := loadBatch(ctx, outbox.DB, viewer, request.Rates)
	if err != nil {
		return result, 0, err
	}
	byKey := map[rateKey]int{}
	owners := []string{batch.actor}
	var rows []bson.M
	var previous []float64
	now := util.ISO(time.Now())
	for _, q := range request.Rates {
		key := inputKey(q)
		clientKey := cmp.Or(rateText(q.ID), rateText(q.DisplayID))
		row, prior := batch.normalize(q, key, clientKey, now)
		if row == nil {
			if id := rateText(q.ID); id != "" {
				result.FailedRateIDs = append(result.FailedRateIDs, id)
			}
			continue
		}
		if owner := field(batch.bySync[clientKey], "ownerUserId"); owner != "" && owner != batch.actor {
			owners = append(owners, owner)
		}
		result.SyncedRateIDs = append(result.SyncedRateIDs, cmp.Or(rateText(q.ID), field(row, "syncKey")))
		if i, ok := byKey[key]; ok {
			rows[i] = row
		} else {
			byKey[key] = len(rows)
			rows = append(rows, row)
			previous = append(previous, prior)
		}
	}
	if len(rows) == 0 {
		return result, 0, nil
	}
	if _, err = persistRatings(ctx, outbox.DB, rows, batch.evidence); err != nil {
		return result, 0, err
	}
	unlock()
	return result, int64(len(rows)), finishRatings(ctx, outbox, rows, previous, batch.users, owners, refresh)
}
