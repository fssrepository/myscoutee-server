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

func QueryTickets(ctx context.Context, db *mongo.Database, account, order string, page, size int) ([]bson.M, int, error) {
	rows := []bson.M{}
	if account == "" {
		return rows, 0, nil
	}
	profiles, err := data.Find[bson.M](ctx, db.Collection("users"), bson.M{"accountUserId": account}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil {
		return nil, 0, err
	}
	holders := []string{account}
	for _, p := range profiles {
		if id := text(p, "userId"); id != "" {
			holders = append(holders, id)
		}
	}
	snapshots, err := events.TicketSnapshots(ctx, db, holders)
	if err != nil {
		return nil, 0, err
	}
	past := strings.EqualFold(strings.TrimSpace(order), "past")
	now := time.Now().UnixMilli()
	snapshots = slices.DeleteFunc(snapshots, func(s events.Snapshot) bool {
		end := util.SortableDate(text(s.Event, "endAtIso"))
		if end == 0 {
			end = util.SortableDate(text(s.Event, "startAtIso"))
		}
		return (end < now) != past
	})
	slices.SortStableFunc(snapshots, func(a, b events.Snapshot) int {
		return cmp.Compare(util.SortableDate(text(a.Event, "startAtIso")), util.SortableDate(text(b.Event, "startAtIso")))
	})
	if past {
		slices.Reverse(snapshots)
	}
	total := len(snapshots)
	size = max(1, size)
	start := total
	if page = max(0, page); page <= total/size {
		start = page * size
	}
	snapshots = snapshots[start : start+min(size, total-start)]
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
		return nil, 0, err
	}
	names, err := summarize(ctx, db, "communityGroups", "_id", groups, bson.M{"name": 1})
	if err != nil {
		return nil, 0, err
	}
	for _, s := range snapshots {
		rows = append(rows, ticket(s, owners[text(s.Event, "creatorUserId")], names[text(s.Event, "workspaceGroupId")]))
	}
	return rows, total, nil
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
