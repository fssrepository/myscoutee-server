package service

import (
	"cmp"
	"context"
	"net/url"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func projectMutualMeetings(ctx context.Context, db *mongo.Database, rates []bson.M, refresh RefreshViewers) error {
	pairs := map[pairKey]api.Meeting{}
	for _, r := range rates {
		if field(r, "mode") != "single" || r["met"] != true || rateScore(r["scoreGiven"]) <= 0 || rateScore(r["scoreReceived"]) <= 0 {
			continue
		}
		pair := ratingPair(r)
		if pair.left == "" {
			continue
		}
		date := rateMillis(cmp.Or(field(r, "updatedDate"), field(r, "createdDate")), time.Now().UnixMilli(), false)
		pairs[pair] = api.Meeting{Left: pair.left, Right: pair.right, EventID: field(r, "metEventId"), EventName: field(r, "eventName"), ProjectedAtMS: date}
	}
	if len(pairs) == 0 {
		return nil
	}
	meetings := make([]api.Meeting, 0, len(pairs))
	var viewers []string
	for _, m := range pairs {
		meetings = append(meetings, m)
		viewers = append(viewers, m.Left, m.Right)
	}
	if err := api.ProjectMeetings(ctx, db, meetings); err != nil {
		return err
	}
	return refresh(ctx, db, viewers)
}
func notifyRating(ctx context.Context, outbox jobs.Outbox, r bson.M, previous float64) error {
	if score := rateScore(r["scoreGiven"]); score <= 0 || score == previous {
		return nil
	}
	k := naturalKey(r)
	ids := []string{}
	for _, uid := range util.DistinctIDs([]string{k.first, k.second}) {
		if uid != k.owner {
			ids = append(ids, uid)
		}
	}
	if len(ids) == 0 {
		return nil
	}
	id := rateID(r)
	link := "/game?ratings=1"
	payload := map[string]string{"rateId": id, "mode": k.mode, "senderUserId": k.owner}
	if k.campaign != "" {
		link += "&campaignId=" + url.QueryEscape(k.campaign)
		payload["campaignId"] = k.campaign
	}
	const icon = "/assets/logo/heart.webp"
	_, err := outbox.Enqueue(ctx, notify.NotificationIntent{Type: "user-rated", EntityType: "user-rate", EntityID: id, RecipientScope: "rated-users", RecipientUserIDs: ids, Title: "New rating", Body: "You received a new rating.", ClickURL: link, IconURL: icon, BadgeURL: icon, Tag: "user-rated-" + id, Payload: payload, CreatedUser: k.owner})
	return err
}
func finishRatings(ctx context.Context, outbox jobs.Outbox, rows []bson.M, previous []float64, users map[string]bson.M, owners []string, refresh RefreshViewers) error {
	db := outbox.DB
	for _, uid := range rateParticipants(rows) {
		if err := UserChanged(ctx, db, users[uid]); err != nil {
			return err
		}
	}
	if err := projectMutualMeetings(ctx, db, rows, refresh); err != nil {
		return err
	}
	for i, r := range rows {
		if err := notifyRating(ctx, outbox, r, previous[i]); err != nil {
			return err
		}
	}
	return refreshHomeRatings(ctx, db, owners, rows)
}
