package service

import (
	"cmp"
	"context"
	"math"
	"slices"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	data "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
)

func text(d bson.M, k string) string { s, _ := d[k].(string); return strings.TrimSpace(s) }
func optional(s string) any {
	if s == "" {
		return nil
	}
	return s
}

func summarize(ctx context.Context, db *mongo.Database, collection, key string, ids []string, projection bson.M) (map[string]bson.M, error) {
	out := map[string]bson.M{}
	if len(ids) == 0 {
		return out, nil
	}
	rows, err := data.Find[bson.M](ctx, db.Collection(collection), bson.M{key: bson.M{"$in": util.DistinctIDs(ids)}}, options.Find().SetProjection(projection))
	if err != nil {
		return nil, err
	}
	for _, row := range rows {
		out[text(row, key)] = row
	}
	return out, nil
}

func QueryTickets(ctx context.Context, db *mongo.Database, account, order string) ([]bson.M, error) {
	rows := []bson.M{}
	if account == "" {
		return rows, nil
	}
	profiles, err := data.Find[bson.M](ctx, db.Collection("users"), bson.M{"accountUserId": account}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil {
		return nil, err
	}
	holders := []string{account}
	for _, p := range profiles {
		if id := text(p, "userId"); id != "" {
			holders = append(holders, id)
		}
	}
	snapshots, err := events.TicketSnapshots(ctx, db, holders)
	if err != nil {
		return nil, err
	}
	var creators, groups []string
	for _, s := range snapshots {
		if id := text(s.Event, "creatorUserId"); id != "" {
			creators = append(creators, id)
		}
		if id := text(s.Event, "workspaceGroupId"); id != "" {
			groups = append(groups, id)
		}
	}
	owners, err := summarize(ctx, db, "users", "userId", creators, bson.M{"userId": 1, "name": 1, "images": 1})
	if err != nil {
		return nil, err
	}
	names, err := summarize(ctx, db, "communityGroups", "_id", groups, bson.M{"name": 1})
	if err != nil {
		return nil, err
	}
	past := strings.EqualFold(strings.TrimSpace(order), "past")
	now := time.Now().UnixMilli()
	for _, s := range snapshots {
		e := s.Event
		end := util.SortableDate(text(e, "endAtIso"))
		if end == 0 {
			end = util.SortableDate(text(e, "startAtIso"))
		}
		if (end < now) == past {
			rows = append(rows, ticket(s, owners[text(e, "creatorUserId")], names[text(e, "workspaceGroupId")]))
		}
	}
	slices.SortStableFunc(rows, func(a, b bson.M) int {
		return cmp.Compare(util.SortableDate(text(a, "dateIso")), util.SortableDate(text(b, "dateIso")))
	})
	if past {
		slices.Reverse(rows)
	}
	return rows, nil
}

func ticket(s events.Snapshot, owner, group bson.M) bson.M {
	e, c := s.Event, s.Credential
	creator := cmp.Or(text(owner, "name"), text(e, "creatorName"))
	avatar := ""
	if images := accounts.ProfileStrings(owner["images"]); len(images) > 0 {
		avatar = images[0]
	}
	id := text(c, "_id")
	if v, ok := c["_id"].(bson.ObjectID); ok {
		id = v.Hex()
	}
	rev := []string{id}
	for _, k := range strings.Fields("code status issuedAtIso usedAtIso") {
		rev = append(rev, text(c, k))
	}
	for _, k := range strings.Fields("status title subtitle timeframe startAtIso endAtIso imageUrl visibility") {
		rev = append(rev, text(e, k))
	}
	rev = append(rev, creator, avatar)
	distance, ok := e["distanceKm"].(float64)
	if !ok {
		distance = float64(accounts.Count(e["distanceKm"]))
	}
	start := optional(text(e, "startAtIso"))
	initials := text(e, "creatorInitials")
	// EventParticipationTicketService has already excluded creators and admins.
	result := bson.M{
		"id": text(e, "sourceId"), "holderUserId": text(e, "ownerUserId"), "scanCode": c["code"], "usedAtIso": optional(text(c, "usedAtIso")),
		"type": "events", "isAdmin": false, "detail": text(e, "timeframe"), "dateIso": start, "startAt": start, "endAt": optional(text(e, "endAtIso")),
		"distanceMetersExact": max(0, int(math.Round(distance*1000))), "avatarInitials": initials, "creatorInitials": initials,
		"creatorName": creator, "creatorAvatarUrl": nil, "revision": strings.Join(rev, "\x1f") + ":" + text(group, "name"),
		"workspaceGroupId": e["workspaceGroupId"], "workspaceGroupName": group["name"],
	}
	if owner != nil {
		result["creatorAvatarUrl"] = avatar
	}
	for _, k := range strings.Fields("status title subtitle imageUrl visibility") {
		result[k] = text(e, k)
	}
	return result
}

func TicketPage(rows []bson.M, page, size int) bson.M {
	size = max(1, size)
	start := len(rows)
	if page = max(0, page); page <= len(rows)/size {
		start = page * size
	}
	return bson.M{"items": rows[start : start+min(size, len(rows)-start)], "total": len(rows)}
}
