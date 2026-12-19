package service

import (
	"cmp"
	"context"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf16"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/api"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/document"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	chats "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	campaigns "github.com/fssrepository/myscoutee-server/go/domain/campaigns/service"
	"github.com/fssrepository/myscoutee-server/go/domain/chat/dto"
	community "github.com/fssrepository/myscoutee-server/go/domain/community/service"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

func EnsureServiceChat(ctx context.Context, c chats.Chats, req dto.ServiceRequest) (bson.M, int) {
	user := mapper.Text(c.Profile, "userId")
	if user == "" {
		return nil, 401
	}
	kind := strings.ToLower(strings.TrimSpace(req.ServiceContext))
	switch kind {
	case "case":
		return ensureCaseChat(ctx, c, user, strings.TrimSpace(req.CaseID), strings.TrimSpace(req.CaseOfferID))
	case "campaign":
		return ensureCampaignChat(ctx, c, user, strings.TrimSpace(req.CampaignID))
	case "groupsupport":
		return ensureAnnouncementChat(ctx, c, user, strings.TrimSpace(req.AnnouncementID))
	case "event", "asset":
		return ensureOwnerChat(ctx, c, user, kind, req)
	default:
		return nil, 400
	}
}

func ensureOwnerChat(ctx context.Context, c chats.Chats, user, kind string, req dto.ServiceRequest) (bson.M, int) {
	eventID, sub, assetID := strings.TrimSpace(req.EventID), strings.TrimSpace(req.SubEventID), strings.TrimSpace(req.AssetID)
	if eventID == "" {
		return nil, 400
	}
	event, err := events.FindByIDOrSourceID(ctx, c.DB, eventID)
	if err != nil {
		return nil, 503
	}
	if event == nil {
		return nil, 404
	}
	text := mapper.Text
	target := cmp.Or(text(*event, "creatorUserId"), text(*event, "ownerUserId"))
	id, subject, prefix := "c-service-event-"+eventID+"-"+user, text(*event, "title"), "Event Service"
	if kind == "asset" {
		if sub == "" || assetID == "" {
			return nil, 400
		}
		asset, err := assets.FindByIDOrAssetID(ctx, c.DB, assetID)
		if err != nil {
			return nil, 503
		}
		if asset == nil {
			return nil, 404
		}
		target = text(*asset, "ownerUserId")
		id, subject, prefix = "c-service-asset-"+assetID+"-"+sub+"-"+user, text(*asset, "title"), "Asset Service"
	}
	profiles, err := c.Profiles(ctx, []string{target})
	if err != nil {
		return nil, 503
	}
	owner := profiles[target]
	if owner == nil {
		return nil, 404
	}
	if requested := strings.TrimSpace(req.TargetUserID); kind == "event" && requested != "" && requested != target {
		return nil, 403
	}
	if target == user {
		return nil, 400
	}
	avatar := cmp.Or(text(owner, "initials"), mapper.MessageInitials(cmp.Or(text(owner, "name"), target)))
	start, end := text(*event, "startAtIso"), text(*event, "endAtIso")
	if sub != "" {
		entries, _ := (*event)["subEvents"].(bson.A)
		for _, v := range entries {
			item, _ := v.(bson.M)
			if text(item, "id") == sub {
				start, end = cmp.Or(text(item, "startAt"), start), cmp.Or(text(item, "endAt"), end)
				break
			}
		}
	}
	if subject != "" {
		prefix += " · " + subject
	}
	title := cmp.Or(strings.TrimSpace(req.Title), prefix)
	last := cmp.Or(strings.TrimSpace(req.LastMessage), "Service chat for "+cmp.Or(subject, kind)+".")
	rows, err := c.FindByChatID(ctx, id)
	if err != nil {
		return nil, 503
	}
	members := []string{user, target}
	fields := bson.M{"channelType": "serviceEvent", "title": title, "lastMessage": last, "lastSenderId": target, "dateIso": util.ISO(time.Now()), "ownerId": eventID, "eventId": eventID, "ownerStatus": (*event)["status"], "subEventId": mapper.Nullable(sub), "revision": int64(1)}
	for i := range rows {
		old := &rows[i]
		if slices.Contains(members, old.OwnerUserID) {
			fields = bson.M{"channelType": old.ChannelType, "title": old.Title, "lastMessage": old.LastMessage, "lastSenderId": old.LastSenderID, "dateIso": old.DateISO, "ownerId": old.OwnerID, "eventId": old.EventID, "ownerStatus": old.OwnerStatus, "subEventId": mapper.Nullable(old.SubEventID), "revision": mapper.Revision(old)}
			break
		}
	}
	collection := c.DB.Collection(api.ChatCollection)
	for _, recipient := range members {
		mutable := bson.M{"memberIds": members, "avatar": avatar, "contextStartAtIso": mapper.Nullable(start), "contextEndAtIso": mapper.Nullable(end)}
		idx := slices.IndexFunc(rows, func(v api.Chat) bool { return v.OwnerUserID == recipient })
		if idx >= 0 {
			row := &rows[idx]
			if slices.Equal(row.MemberIDs, members) && avatar == row.Avatar && start == row.ContextStartAtISO && end == row.ContextEndAtISO {
				continue
			}
			_, err = collection.UpdateOne(ctx, bson.M{"_id": row.MongoID}, bson.M{"$set": mutable, "$inc": bson.M{"revision": int64(1)}})
		} else {
			unread := int64(0)
			if len(rows) > 0 {
				unread, err = c.DB.Collection(document.ChatMessageCollection).CountDocuments(ctx, bson.M{"chatId": id, "senderAvatar.id": bson.M{"$ne": recipient}, "readBy.id": bson.M{"$ne": recipient}})
				if err != nil {
					return nil, 503
				}
			}
			fields["id"], fields["ownerUserId"], fields["unread"] = id, recipient, int32(min(unread, 2147483647))
			_, err = collection.UpdateOne(ctx, bson.M{"_id": chats.OwnerKey(recipient, id)}, bson.M{"$setOnInsert": fields, "$set": mutable}, options.UpdateOne().SetUpsert(true))
		}
		if err != nil {
			return nil, 503
		}
	}
	if err := removeStaleCopies(ctx, c, rows, members); err != nil {
		return nil, 503
	}
	return c.ByID(ctx, id)
}

func removeStaleCopies(ctx context.Context, c chats.Chats, rows []api.Chat, members []string) error {
	for i := range rows {
		row := &rows[i]
		if slices.Contains(members, row.OwnerUserID) {
			continue
		}
		// Only the writer that removed the copy decrements its owner's unread counters.
		old, err := store.One[api.Chat](c.DB.Collection(api.ChatCollection).FindOneAndDelete(ctx, bson.M{"_id": row.MongoID, "id": row.ChatID, "ownerUserId": row.OwnerUserID}))
		if err != nil {
			return err
		}
		if old != nil {
			if err = c.AdjustCounters(ctx, old, -mapper.Unread(old)); err != nil {
				return err
			}
		}
	}
	return nil
}

func syncResourceChat(ctx context.Context, c chats.Chats, id, channel, owner, title, offer string, members []string) error {
	rows, err := c.FindByChatID(ctx, id)
	if err != nil {
		return err
	}
	members = util.DistinctIDs(members)
	existing := map[string]string{}
	for _, row := range rows {
		existing[row.OwnerUserID] = row.MongoID
	}
	avatar := "W"
	if channel == "case" {
		avatar = "C"
	}
	now := util.ISO(time.Now())
	writes := make([]mongo.WriteModel, 0, len(members))
	for _, member := range members {
		key := cmp.Or(existing[member], chats.OwnerKey(member, id))
		insert := bson.M{"id": id, "ownerUserId": member, "unread": 0, "lastMessage": "", "lastSenderId": "", "dateIso": now, "avatar": avatar}
		fields := bson.M{"channelType": channel, "ownerId": mapper.Nullable(owner), "title": title, "caseOfferId": mapper.Nullable(offer), "memberIds": members}
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(bson.M{"_id": key}).SetUpdate(bson.M{"$setOnInsert": insert, "$set": fields, "$inc": bson.M{"revision": int64(1)}}).SetUpsert(true))
	}
	if len(writes) > 0 {
		if _, err = c.DB.Collection(api.ChatCollection).BulkWrite(ctx, writes, options.BulkWrite().SetOrdered(false)); err != nil {
			return err
		}
	}
	return removeStaleCopies(ctx, c, rows, members)
}

func ensureCampaignChat(ctx context.Context, c chats.Chats, user, id string) (bson.M, int) {
	row, rated, err := campaigns.OrganizerContact(ctx, c.DB, id, user, mapper.Text(c.Profile, "workspaceGroupId"))
	if err != nil {
		return nil, 503
	}
	if row == nil {
		return nil, 404
	}
	if !rated {
		return nil, 403
	}
	key := "c-campaign-" + id + "-" + user
	if err = syncResourceChat(ctx, c, key, "campaign", id, mapper.Text(*row, "title"), "", []string{user, mapper.Text(*row, "ownerUserId")}); err != nil {
		return nil, 503
	}
	return c.ByID(ctx, key)
}

func ensureAnnouncementChat(ctx context.Context, c chats.Chats, user, id string) (bson.M, int) {
	row, err := community.Announcement(ctx, c.DB, id)
	if err != nil {
		return nil, 503
	}
	group := mapper.Text(c.Profile, "workspaceGroupId")
	if row == nil || group == "" || (*row)["status"] != "published" || (*row)["communityId"] != group {
		return nil, 404
	}
	live, err := store.One[bson.M](c.DB.Collection("communityGroups").FindOne(ctx, bson.M{"_id": store.MongoID(group), "lifecycleStatus": bson.M{"$nin": bson.A{"deleted", "under-review"}}}))
	if err != nil {
		return nil, 503
	}
	if live == nil {
		return nil, 403
	}
	owner := mapper.Text(*live, "ownerUserId")
	account := cmp.Or(mapper.Text(c.Profile, "accountUserId"), user)
	roster, err := store.Find[bson.M](ctx, c.DB.Collection("activityMembers"), bson.M{"ownerType": "community", "ownerId": group, "userId": bson.M{"$in": []string{owner, account}}, "status": "accepted"}, options.Find().SetProjection(bson.M{"userId": 1, "role": 1}))
	if err != nil {
		return nil, 503
	}
	joined, managed := false, false
	for _, member := range roster {
		joined = joined || member["userId"] == account
		managed = managed || member["userId"] == owner && member["role"] == "Admin"
	}
	if !joined {
		return nil, 403
	}
	admin := "group:" + group + ":" + owner
	if user == admin || !managed {
		return nil, 409
	}
	profiles, err := c.Profiles(ctx, []string{admin})
	if err != nil {
		return nil, 503
	}
	if profiles[admin] == nil {
		return nil, 409
	}
	key := "c-moderation-group-" + user
	if err = syncResourceChat(ctx, c, key, "groupSupport", "", mapper.Text(*live, "name"), "", []string{user, admin}); err != nil {
		return nil, 503
	}
	return c.ByID(ctx, key)
}

func ensureCaseChat(ctx context.Context, c chats.Chats, user, id, offer string) (bson.M, int) {
	if mapper.Text(c.Profile, "workspaceGroupId") != groups.BaseIDs[1] {
		return nil, 404
	}
	item, err := community.Conversation(ctx, c.DB, id)
	if err != nil {
		return nil, 503
	}
	account := cmp.Or(mapper.Text(c.Profile, "accountUserId"), user)
	if item == nil || !item.Includes(account, offer) {
		return nil, 404
	}
	if err = SyncCaseChat(ctx, c, id, item); err != nil {
		return nil, 503
	}
	key := "c-case-" + id
	if offer != "" {
		key = "c-case-offer-" + id + "-" + offer
	}
	return c.ByID(ctx, key)
}

func SyncCaseChat(ctx context.Context, c chats.Chats, id string, item *community.CaseConversation) error {
	profiles, err := store.Find[bson.M](ctx, c.DB.Collection("users"), bson.M{"workspaceGroupId": groups.BaseIDs[1], "accountUserId": bson.M{"$in": item.Participants}}, options.Find().SetProjection(bson.M{"accountUserId": 1, "userId": 1}))
	if err != nil {
		return err
	}
	byAccount := map[string]string{}
	for _, profile := range profiles {
		account := mapper.Text(profile, "accountUserId")
		if byAccount[account] == "" {
			byAccount[account] = mapper.Text(profile, "userId")
		}
	}
	members := func(offer string) []string {
		result := []string{}
		for _, account := range item.Participants {
			if profile := byAccount[account]; profile != "" && item.Includes(account, offer) {
				result = append(result, profile)
			}
		}
		return result
	}
	if err = syncResourceChat(ctx, c, "c-case-"+id, "case", id, item.Title, "", members("")); err != nil {
		return err
	}
	for _, offer := range item.Offers {
		key := cmp.Or(offer.ID, offer.MongoID)
		if key == "" {
			continue
		}
		title := item.Title + " · " + strconv.FormatFloat(offer.Amount, 'f', -1, 64) + " " + offer.Currency
		if err = syncResourceChat(ctx, c, "c-case-offer-"+id+"-"+key, "case", id, title, key, members(key)); err != nil {
			return err
		}
	}
	return nil
}

func SyncMainEventChat(ctx context.Context, c chats.Chats, event bson.M, participants []string) error {
	_, err := SyncPublishedMainEventChat(ctx, c, event, participants)
	return err
}

func SyncPublishedMainEventChat(ctx context.Context, c chats.Chats, event bson.M, participants []string) ([]string, error) {
	id := mapper.Text(event, "sourceId")
	members := util.DistinctIDs(participants)
	if id == "" || len(members) == 0 {
		return nil, nil
	}
	created := []string{}
	slices.SortFunc(members, func(a, b string) int { return slices.Compare(utf16.Encode([]rune(a)), utf16.Encode([]rune(b))) })
	existing, err := c.FindByChatID(ctx, id)
	if err != nil {
		return nil, err
	}
	owners := make(map[string]*api.Chat, len(existing))
	for i := range existing {
		if row := &existing[i]; owners[row.OwnerUserID] == nil {
			owners[row.OwnerUserID] = row
		}
	}
	start, end := mapper.Text(event, "startAtIso"), mapper.Text(event, "endAtIso")
	now := util.ISO(time.Now())
	writes := make([]mongo.WriteModel, 0, len(members))
	for _, uid := range members {
		key := chats.OwnerKey(uid, id)
		insert := bson.M{"id": id, "ownerUserId": uid, "unread": 0, "lastMessage": "", "lastSenderId": nil, "dateIso": now}
		fields := bson.M{"avatar": cmp.Or(mapper.Text(event, "avatar"), "SY"), "title": cmp.Or(mapper.Text(event, "title"), "Random Room"), "channelType": "mainEvent", "ownerId": id, "eventId": id, "ownerStatus": "A", "memberIds": members, "contextStartAtIso": mapper.Nullable(start), "contextEndAtIso": mapper.Nullable(end)}
		update := bson.M{"$setOnInsert": insert, "$set": fields, "$unset": bson.M{"subEventId": "", "groupId": "", "distanceKm": "", "distanceMetersExact": "", "supportCase": ""}}
		// Joining alone does not revise the event window. Message writes own unread and summary fields.
		current := owners[uid]
		if current == nil {
			created = append(created, uid)
			insert["revision"] = int64(1)
		} else {
			key = current.MongoID
			if current.ContextStartAtISO != start || current.ContextEndAtISO != end {
				fields["revision"] = mapper.Revision(current) + 1
			} else if current.Revision == nil || *current.Revision < 1 {
				fields["revision"] = int64(1)
			}
		}
		writes = append(writes, mongo.NewUpdateOneModel().SetFilter(bson.M{"_id": key}).SetUpdate(update).SetUpsert(true))
	}
	if _, err = c.DB.Collection(api.ChatCollection).BulkWrite(ctx, writes, options.BulkWrite().SetOrdered(false)); err != nil {
		return nil, err
	}
	return created, removeStaleCopies(ctx, c, existing, members)
}

func PostSystemMessage(ctx context.Context, c chats.Chats, id, body, kind string) int {
	return systemMessage(ctx, c, id, body, kind, false)
}

func EnsureInitialSystemMessage(ctx context.Context, c chats.Chats, id, body, kind string) int {
	return systemMessage(ctx, c, id, body, cmp.Or(strings.TrimSpace(kind), "welcome"), true)
}

func systemMessage(ctx context.Context, c chats.Chats, id, body, kind string, initial bool) int {
	id, body = strings.TrimSpace(id), strings.TrimSpace(body)
	if id == "" || body == "" {
		return 200
	}
	records, err := c.FindByChatID(ctx, id)
	if err != nil {
		return 503
	}
	if len(records) == 0 {
		return 200
	}
	snapshot := chats.Snapshot{Records: records}
	if err = c.EnsureOwners(ctx, &snapshot, ""); err != nil {
		return 503
	}
	now := time.Now().UTC()
	m := &document.ChatMessage{ChatID: id, ID: util.UUID(), ClientID: cmp.Or(strings.TrimSpace(kind), "system"), Sender: "System", SenderAvatar: &document.ChatAvatarRecord{Initials: "MS", Gender: "system"}, Text: body, Time: now.Format("3:04 PM"), SentAtISO: util.ISO(now), Mine: new(false), ReadBy: []document.ChatReadAvatarRecord{}, Reactions: []document.ChatMessageReactionRecord{}, Attachments: []document.ChatMessageAttachmentRecord{}}
	event, source := "chat.message.system", "system"
	if initial {
		m.ID = "system:" + m.ClientID
		m.Sender = "MyScoutee System"
		event, source = "chat.message.system.initial", m.ClientID
	}
	_, status := c.InsertMessage(ctx, snapshot.Records, m, "", initial, event, source)
	return status
}
