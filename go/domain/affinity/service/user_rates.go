package service

import (
	"cmp"
	"context"
	"math"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	distance "github.com/fssrepository/myscoutee-server/go/common/util"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	"github.com/fssrepository/myscoutee-server/go/domain/affinity/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func rateID(row bson.M) string {
	if oid, ok := row["_id"].(bson.ObjectID); ok {
		return oid.Hex()
	}
	return field(row, "_id")
}
func rateText(v *string) string {
	if v == nil {
		return ""
	}
	return strings.TrimSpace(*v)
}
func optionalRateText(v string) *string {
	v = strings.TrimSpace(v)
	if v == "" {
		return nil
	}
	return &v
}
func rateScore(v any) float64 { return min(10, max(0, number(v, 0))) }
func rateMillis(raw string, fallback int64, end bool) int64 {
	if t, err := time.Parse(time.RFC3339Nano, raw); err == nil {
		return t.UnixMilli()
	}
	if t, err := time.Parse(time.DateOnly, raw); err == nil {
		if end {
			return t.UnixMilli() + 86_399_999
		}
		return t.UnixMilli()
	}
	return fallback
}
func rateDirection(given, received float64, met bool) string {
	switch {
	case met:
		return "met"
	case given > 0 && received > 0:
		return "mutual"
	case given > 0:
		return "given"
	case received > 0:
		return "received"
	}
	return ""
}
func rateSnapshot(row bson.M, id string) bson.M {
	detail := object(object(row["ratingSnapshots"])[id])
	if detail == nil {
		return nil
	}
	return bson.M{"version": detail["version"], "profileType": detail["profileType"], "criteria": detail["criteria"], "average": detail["average"]}
}

func rateItem(row, viewer bson.M, now time.Time) (dto.RateMenuItem, bool) {
	id := field(viewer, "userId")
	owner, first, second := field(row, "ownerUserId"), field(row, "relatedUserId"), field(row, "secondaryRelatedUserId")
	item := dto.RateMenuItem{HappenedAt: field(row, "createdDate")}
	if row["distanceMetersExact"] != nil {
		d := int32(accounts.Count(row["distanceMetersExact"]))
		item.DistanceMetersExact = &d
	}
	if row["aggregated"] == true {
		if id != first && id != second || slices.Contains(accounts.ProfileStrings(row["ratedUserIds"]), id) {
			return item, false
		}
		item.UserID = first
		if id == first {
			item.UserID = second
		}
		item.ID = "pair-received:" + id + ":" + item.UserID
		item.Mode, item.Direction, item.EventName = "pair", "received", "Pair rate"
		item.SocialContext = optionalRateText(field(row, "socialContext"))
		item.BridgeUserID = optionalRateText(field(row, "bridgeUserId"))
		if row["bridgeCount"] != nil {
			n := int32(number(row["bridgeCount"], 0))
			item.BridgeCount = &n
		}
		item.ScoreReceived = number(row["scoreReceived"], 0)
		item.RatingSnapshot = rateSnapshot(row, "aggregate")
		item.RatingDomain = optionalRateText("dating-pair")
		return item, item.UserID != ""
	}
	if owner == "" || id != owner && id != first && id != second {
		return item, false
	}
	item.ID = field(row, "syncKey")
	if item.ID == "" {
		item.ID = rateID(row)
	}
	item.HappenedAt = util.FirstNonBlank(item.HappenedAt, field(row, "updatedDate"), util.ISO(now))
	item.Met = row["met"] == true
	item.ScoreGiven, item.ScoreReceived = rateScore(row["scoreGiven"]), rateScore(row["scoreReceived"])
	if id != owner {
		item.ScoreGiven, item.ScoreReceived = item.ScoreReceived, item.ScoreGiven
	}
	given, received := item.ScoreGiven, item.ScoreReceived
	item.Direction = rateDirection(given, received, item.Met && (given > 0) == (received > 0))
	if item.Direction == "" || item.Direction == "met" && rateMillis(item.HappenedAt, 0, false) > now.UnixMilli() {
		return item, false
	}
	social := field(row, "socialContext")
	if strings.EqualFold(field(row, "mode"), "pair") {
		if id != owner || first == "" || second == "" || first == second {
			return item, false
		}
		if item.Direction != "met" {
			if (id == first || id == second) && given <= 0 && received > 0 {
				return item, false
			}
			item.Direction = "given"
		}
		item.Mode, item.UserID, item.SecondaryUserID = "pair", first, &second
		if social == "separated-friends" {
			n := int32(2)
			item.SocialContext = &social
			item.BridgeCount = &n
		}
	} else {
		item.Mode, item.UserID = "individual", first
		if id != owner {
			item.UserID = owner
		}
		if item.UserID == "" || item.UserID == id {
			return item, false
		}
		if social == "friends-in-common" {
			item.SocialContext = &social
			if bridge := field(row, "bridgeUserId"); bridge != "" && bridge != id && bridge != item.UserID {
				item.BridgeUserID = &bridge
			}
			if row["bridgeCount"] != nil {
				n := int32(max(1, accounts.Count(row["bridgeCount"])))
				item.BridgeCount = &n
			}
		}
	}
	item.EventName = field(row, "eventName")
	if item.EventName == "" {
		item.EventName = "Rate"
		if item.Direction == "met" {
			item.EventName = "Met"
		}
	}
	if item.DistanceMetersExact == nil {
		meters, _ := distance.HaversineMeters(viewer, bson.M{"locationCoordinates": row["ownerLocation"]})
		d := int32(math.Round(meters))
		item.DistanceMetersExact = &d
	}
	item.RatingSnapshot = rateSnapshot(row, id)
	item.CampaignID = optionalRateText(field(row, "campaignId"))
	if item.CampaignID != nil {
		item.RatingDomain = optionalRateText("campaign")
	}
	return item, true
}

func campaignItems(items []dto.RateMenuItem, viewer, campaign string) []dto.RateMenuItem {
	groups := map[string][]dto.RateMenuItem{}
	result := []dto.RateMenuItem{}
	for _, v := range items {
		if v.Mode == "individual" {
			groups[v.UserID] = append(groups[v.UserID], v)
		} else {
			result = append(result, v)
		}
	}
	for id, rows := range groups {
		slices.SortStableFunc(rows, func(a, b dto.RateMenuItem) int { return strings.Compare(b.HappenedAt, a.HappenedAt) })
		item := rows[0]
		item.ID = "game-card:" + viewer + ":" + id + ":campaign:" + campaign
		// The query is scoped to one campaign. Its latest positive value wins in each direction.
		for _, row := range rows {
			if item.ScoreGiven <= 0 {
				item.ScoreGiven = row.ScoreGiven
			}
			if item.ScoreReceived <= 0 {
				item.ScoreReceived = row.ScoreReceived
			}
			if item.RatingSnapshot == nil {
				item.RatingSnapshot = row.RatingSnapshot
			}
			item.Met = item.Met || row.Met
		}
		item.ScoreGiven = math.Round(item.ScoreGiven*100) / 100
		item.ScoreReceived = math.Round(item.ScoreReceived*100) / 100
		item.Direction = rateDirection(item.ScoreGiven, item.ScoreReceived, item.Met)
		result = append(result, item)
	}
	return result
}

func rateQuery(id, campaign string) bson.M {
	participant := bson.A{bson.M{"relatedUserId": id}, bson.M{"secondaryRelatedUserId": id}}
	if campaign != "" {
		return bson.M{"campaignId": campaign, "$or": append(participant, bson.M{"ownerUserId": id})}
	}
	return bson.M{"campaignId": nil, "$or": bson.A{
		bson.M{"mode": "single", "$or": bson.A{bson.M{"ownerUserId": id}, bson.M{"relatedUserId": id}}},
		bson.M{"mode": "pair", "aggregated": bson.M{"$ne": true}, "ownerUserId": id, "scoreGiven": bson.M{"$gt": 0}},
		bson.M{"mode": "pair", "aggregated": true, "ratedUserIds": bson.M{"$ne": id}, "$or": participant},
	}}
}
func rateDomain(ctx context.Context, db *mongo.Database, workspace string) (string, error) {
	if workspace != "" {
		var group struct {
			Kind string `bson:"groupType"`
		}
		err := db.Collection("communityGroups").FindOne(ctx, bson.M{"_id": store.MongoID(workspace)}, options.FindOne().SetProjection(bson.M{"groupType": 1})).Decode(&group)
		if err != nil && err != mongo.ErrNoDocuments {
			return "", err
		}
		switch group.Kind {
		case "work":
			return "work", nil
		case "community":
			return "service-interest", nil
		}
	}
	return "dating", nil
}

func rateDisplayIDs(items []dto.RateMenuItem) []string {
	ids := make([]string, 0, len(items))
	for _, v := range items {
		ids = append(ids, v.UserID, rateText(v.SecondaryUserID), rateText(v.BridgeUserID))
	}
	return util.DistinctIDs(ids)
}

func rateItems(ctx context.Context, db *mongo.Database, viewer bson.M, campaign string) ([]dto.RateMenuItem, error) {
	id := field(viewer, "userId")
	items := []dto.RateMenuItem{}
	if id == "" {
		return items, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("userRates"), rateQuery(id, campaign))
	if err != nil {
		return nil, err
	}
	now := time.Now()
	for _, row := range rows {
		if item, ok := rateItem(row, viewer, now); ok {
			items = append(items, item)
		}
	}
	if campaign != "" {
		items = campaignItems(items, id, campaign)
	} else {
		domain, err := rateDomain(ctx, db, field(viewer, "workspaceGroupId"))
		if err != nil {
			return nil, err
		}
		summaries, err := store.Find[bson.M](ctx, db.Collection("campaignRatingSummaries"), bson.M{"$or": bson.A{bson.M{"leftUserId": id}, bson.M{"rightUserId": id}}})
		if err != nil {
			return nil, err
		}
		summarized := map[string]bool{}
		for _, summary := range summaries {
			other := field(summary, "leftUserId")
			if other == id {
				other = field(summary, "rightUserId")
			}
			summarized[other] = true
		}
		items = slices.DeleteFunc(items, func(v dto.RateMenuItem) bool { return v.Mode == "individual" && summarized[v.UserID] })
		for _, summary := range summaries {
			if v, ok := rateItem(object(summary["rate"]), viewer, now); ok {
				v.ID = "game-card:" + id + ":" + v.UserID
				v.CampaignID = nil
				items = append(items, v)
			}
		}
		for i := range items {
			v := &items[i]
			switch {
			case v.Mode == "individual" && summarized[v.UserID]:
				v.RatingDomain = optionalRateText("campaign")
			case v.Mode == "pair" || field(v.RatingSnapshot, "profileType") == "dating-pair":
				v.RatingDomain = optionalRateText("dating-pair")
			default:
				v.RatingDomain = &domain
			}
		}
	}
	users, err := loadRateUsers(ctx, db, rateDisplayIDs(items), true)
	if err != nil {
		return nil, err
	}
	byID := map[string]dto.RateMenuItem{}
	for _, item := range items {
		old, ok := byID[item.ID]
		if item.ID != "" && (!ok || rateMillis(item.HappenedAt, 0, false) >= rateMillis(old.HappenedAt, 0, false)) {
			byID[item.ID] = item
		}
	}
	items = items[:0]
	for _, v := range byID {
		visible := true
		for _, uid := range []string{v.UserID, rateText(v.SecondaryUserID), rateText(v.BridgeUserID)} {
			if uid != "" && uid != id && !profiles.ActivityRateVisible(users[uid]) {
				visible = false
				break
			}
		}
		if visible {
			items = append(items, v)
		}
	}
	return items, nil
}

func loadRateUsers(ctx context.Context, db *mongo.Database, ids []string, brief bool) (map[string]bson.M, error) {
	result := map[string]bson.M{}
	if len(ids) == 0 {
		return result, nil
	}
	opt := options.Find()
	if brief {
		opt.SetProjection(bson.M{"userId": 1, "workspaceGroupId": 1, "operator": 1, "profileStatus": 1, "status": 1, "name": 1, "age": 1, "images": 1, "locationCoordinates": 1})
	}
	users, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": ids}}, opt)
	for _, u := range users {
		result[field(u, "userId")] = u
	}
	return result, err
}

func QueryRates(ctx context.Context, db *mongo.Database, viewer bson.M, campaign string) ([]dto.RateMenuItem, error) {
	result, err := rateItems(ctx, db, viewer, strings.TrimSpace(campaign))
	slices.SortFunc(result, func(a, b dto.RateMenuItem) int {
		return cmp.Or(cmp.Compare(rateMillis(b.HappenedAt, 0, false), rateMillis(a.HappenedAt, 0, false)), strings.Compare(a.ID, b.ID))
	})
	return result, err
}
