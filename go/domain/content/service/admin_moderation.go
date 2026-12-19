package service

import (
	"cmp"
	"context"
	"slices"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	directory "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
)

type Moderation struct {
	DB              *mongo.Database
	Actor           admin.Administrator
	RefreshCounters func(context.Context, *mongo.Database) error
	ReportedChat    func(context.Context, *mongo.Database, string, string, string, string) (any, []bson.M, error)
}

func (m Moderation) scope() string {
	if m.Actor.Group != nil {
		return *m.Actor.Group
	}
	return "main"
}

func reviewMatches(filter string, resolved bool) bool {
	switch strings.ToLower(strings.TrimSpace(filter)) {
	case "resolved", "read", "solved":
		return resolved
	case "unresolved", "new", "open":
		return !resolved
	}
	return true
}

func reviewID(row bson.M) string {
	if id, ok := row["_id"].(bson.ObjectID); ok {
		return id.Hex()
	}
	return mapper.Text(row, "_id")
}

func firstImage(profile bson.M) any {
	images := accounts.ProfileStrings(profile["images"])
	if len(images) > 0 {
		return images[0]
	}
	return nil
}

func reviewFields(row bson.M, fields string) bson.M {
	out := bson.M{"id": reviewID(row)}
	for _, key := range strings.Fields(fields + " createdDate resolvedAtIso resolvedByAdminUserId") {
		out[key] = row[key]
	}
	return out
}

func (m Moderation) report(ctx context.Context, row bson.M, profiles map[string]bson.M) (bson.M, error) {
	t := mapper.Text
	target, actor := t(row, "targetUserId"), t(row, "userId")
	title, messages, err := m.ReportedChat(ctx, m.DB, actor, target, t(row, "chatId"), t(row, "messageId"))
	if err != nil {
		return nil, err
	}
	out := reviewFields(row, "targetUserId handle reason details eventId eventTitle eventStartAtIso memberEntryId sourceType sourceId sourceText chatId messageId assetId assetType warnedAtIso warnedByAdminUserId")
	out["reporterUserId"], out["reporterName"], out["reporterImageUrl"] = actor, cmp.Or(t(profiles[actor], "name"), "Reporter"), firstImage(profiles[actor])
	out["chatTitle"], out["chatMessages"] = title, messages
	return out, nil
}

func (m Moderation) reviewedUser(ctx context.Context, id string, blocked bool, rows []bson.M, profiles map[string]bson.M, support map[string]bson.M) (bson.M, error) {
	u := profiles[id]
	t := mapper.Text
	name, status := "Reported user", "public"
	if blocked {
		name, status = "Blocked user", "blocked"
	}
	var last any
	if len(rows) > 0 {
		last = rows[0]["createdDate"]
	}
	reports := make([]bson.M, 0, len(rows))
	for _, row := range rows {
		report, err := m.report(ctx, row, profiles)
		if err != nil {
			return nil, err
		}
		reports = append(reports, report)
	}
	chat := support["c-support-admin-"+id]
	return bson.M{"userId": id, "name": cmp.Or(t(u, "name"), name), "initials": cmp.Or(t(u, "initials"), "??"), "gender": cmp.Or(t(u, "gender"), "woman"), "city": t(u, "city"), "imageUrl": firstImage(u), "profileStatus": cmp.Or(t(u, "profileStatus"), status), "reportCount": len(reports), "lastReportedAtIso": last, "hasSupportChat": chat != nil, "supportChatUnread": accounts.Count(chat["unread"]), "supportChatId": chat["id"], "reports": reports}, nil
}

func (m Moderation) Dashboard(ctx context.Context, reportsStatus, feedbackStatus string) (bson.M, error) {
	db := m.DB
	t := mapper.Text
	adminID := m.Actor.User.ID
	has, err := db.Collection("users").CountDocuments(ctx, bson.M{"userId": adminID, "activities.chat.supportCases": bson.M{"$ne": nil}}, options.Count().SetLimit(1))
	if err != nil {
		return nil, err
	}
	if has == 0 {
		if err = m.RefreshCounters(ctx, db); err != nil {
			return nil, err
		}
	}
	newest := options.Find().SetSort(bson.M{"createdDate": -1})
	reports, err := store.Find[bson.M](ctx, db.Collection("userReports"), bson.M{}, newest)
	if err != nil {
		return nil, err
	}
	feedback, err := store.Find[bson.M](ctx, db.Collection("userFeedback"), bson.M{}, newest)
	if err != nil {
		return nil, err
	}
	var ids []string
	for _, row := range reports {
		ids = append(ids, t(row, "userId"), t(row, "targetUserId"))
	}
	for _, row := range feedback {
		ids = append(ids, t(row, "userId"))
	}
	filter := bson.M{"$or": bson.A{bson.M{"userId": bson.M{"$in": util.DistinctIDs(ids)}}, bson.M{"profileStatus": "blocked"}}}
	users, err := store.Find[bson.M](ctx, db.Collection("users"), filter, options.Find().SetProjection(bson.M{"userId": 1, "name": 1, "initials": 1, "gender": 1, "city": 1, "images": 1, "profileStatus": 1, "workspaceGroupId": 1}))
	if err != nil {
		return nil, err
	}
	profiles := map[string]bson.M{}
	var keys []string
	for _, u := range users {
		profiles[t(u, "userId")] = u
		keys = append(keys, t(u, "workspaceGroupId"))
	}
	workspaces, err := directory.NotificationWorkspaces(ctx, db, util.DistinctIDs(keys))
	if err != nil {
		return nil, err
	}
	scopeOf := func(id string) string { return cmp.Or(workspaces[t(profiles[id], "workspaceGroupId")].BaseID, "main") }
	counts := map[string]map[string]int{}
	for _, scope := range append([]string{"main"}, groups.BaseIDs...) {
		counts[scope] = map[string]int{"reportsUnresolved": 0, "reportsResolved": 0, "feedbackUnresolved": 0, "feedbackResolved": 0}
	}
	selected := m.scope()
	all, shown := map[string][]bson.M{}, map[string][]bson.M{}
	var targets, blocked, chats []string
	items := []bson.M{}
	for _, kind := range []string{"reports", "feedback"} {
		rows, status := reports, reportsStatus
		if kind == "feedback" {
			rows, status = feedback, feedbackStatus
		}
		for _, row := range rows {
			user := t(row, "userId")
			scope := scopeOf(user)
			resolved := t(row, "resolvedAtIso") != ""
			suffix := "Unresolved"
			if resolved {
				suffix = "Resolved"
			}
			counts[scope][kind+suffix]++
			if scope != selected {
				continue
			}
			if kind == "feedback" {
				if reviewMatches(status, resolved) {
					f := reviewFields(row, "userId category subject details")
					f["userName"], f["userImageUrl"] = cmp.Or(t(profiles[user], "name"), "User"), firstImage(profiles[user])
					items = append(items, f)
				}
				continue
			}
			target := t(row, "targetUserId")
			if target == "" {
				continue
			}
			all[target] = append(all[target], row)
			if reviewMatches(status, resolved) {
				if len(shown[target]) == 0 {
					targets = append(targets, target)
					chats = append(chats, "c-support-admin-"+target)
				}
				shown[target] = append(shown[target], row)
			}
		}
	}
	for _, u := range users {
		id := t(u, "userId")
		if u["profileStatus"] == "blocked" && scopeOf(id) == selected {
			blocked = append(blocked, id)
			chats = append(chats, "c-support-admin-"+id)
		}
	}
	support := map[string]bson.M{}
	if len(chats) > 0 {
		matches, err := store.Find[bson.M](ctx, db.Collection("chats"), bson.M{"id": bson.M{"$in": util.DistinctIDs(chats)}}, options.Find().SetProjection(bson.M{"ownerUserId": 1, "id": 1, "unread": 1}))
		if err != nil {
			return nil, err
		}
		for _, chat := range matches {
			key := t(chat, "id")
			if support[key] == nil || t(chat, "ownerUserId") == adminID {
				support[key] = chat
			}
		}
	}
	reportedUsers, blockedUsers := []bson.M{}, []bson.M{}
	for _, id := range targets {
		row, err := m.reviewedUser(ctx, id, false, shown[id], profiles, support)
		if err != nil {
			return nil, err
		}
		reportedUsers = append(reportedUsers, row)
	}
	slices.SortStableFunc(reportedUsers, func(a, b bson.M) int { return strings.Compare(t(b, "lastReportedAtIso"), t(a, "lastReportedAtIso")) })
	for _, id := range blocked {
		row, err := m.reviewedUser(ctx, id, true, all[id], profiles, support)
		if err != nil {
			return nil, err
		}
		blockedUsers = append(blockedUsers, row)
	}
	return bson.M{"activeAdmin": m.Actor.User, "reportedUsers": reportedUsers, "blockedUsers": blockedUsers, "feedback": items, "reviewCounts": counts[selected], "reviewCountsByScope": counts}, nil
}
