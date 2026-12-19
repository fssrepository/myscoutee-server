package service

import (
	"cmp"
	"context"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func normalizeContacts(rows []dto.NavigatorContact, now string) []dto.NavigatorContact {
	result := make([]dto.NavigatorContact, 0, len(rows))
	index := map[string]int{}
	for _, c := range rows {
		c.ID = strings.TrimSpace(c.ID)
		c.UserID = strings.TrimSpace(c.UserID)
		if now != "" {
			c.ID = cmp.Or(c.ID, c.UserID)
			if c.ID == "" {
				continue
			}
		}
		c.Name = util.FirstNonBlank(c.Name, "Contact")
		c.Initials = strings.TrimSpace(c.Initials)
		c.Gender = strings.TrimSpace(c.Gender)
		if c.Gender != "woman" {
			c.Gender = "man"
		}
		c.City = strings.TrimSpace(c.City)
		c.AvatarURL = strings.TrimSpace(c.AvatarURL)
		c.Headline = strings.TrimSpace(c.Headline)
		c.CreatedAtISO = util.FirstNonBlank(c.CreatedAtISO, now)
		c.UpdatedAtISO = util.FirstNonBlank(c.UpdatedAtISO, now)
		methods := make([]dto.NavigatorContactMethod, 0, len(c.Methods))
		for _, m := range c.Methods {
			m.Value = strings.TrimSpace(m.Value)
			if m.Value == "" {
				continue
			}
			m.ID = strings.TrimSpace(m.ID)
			if now != "" && m.ID == "" {
				m.ID = "method-" + util.UUID()
			}
			m.Type = strings.TrimSpace(m.Type)
			switch m.Type {
			case "phone", "sms", "whatsapp", "email", "facebook", "instagram", "telegram", "linkedin", "website":
			default:
				m.Type = "phone"
			}
			methods = append(methods, m)
		}
		c.Methods = methods
		if i, ok := index[c.ID]; ok && now != "" {
			result[i] = c
			continue
		}
		index[c.ID] = len(result)
		result = append(result, c)
	}
	return result
}

func NavigatorContacts(ctx context.Context, db *mongo.Database, id string) ([]dto.NavigatorContact, error) {
	if id == "" {
		return []dto.NavigatorContact{}, nil
	}
	rows, err := repository.Contacts(ctx, db, id)
	return normalizeContacts(rows, ""), err
}
func SaveContacts(ctx context.Context, db *mongo.Database, id string, items []dto.NavigatorContact, remove string) ([]dto.NavigatorContact, error) {
	if id == "" || remove != "" && strings.TrimSpace(remove) == "" {
		return []dto.NavigatorContact{}, nil
	}
	now := util.ISO(time.Now())
	rows, err := repository.UpdateContacts(ctx, db, id, normalizeContacts(items, now), strings.TrimSpace(remove), now)
	return normalizeContacts(rows, ""), err
}
func ContactProfile(ctx context.Context, db *mongo.Database, viewer bson.M, target string) (bson.M, error) {
	result := bson.M{"user": nil, "experiences": bson.A{}, "hiddenFields": []string{}}
	target = strings.TrimSpace(target)
	if target == "" {
		return result, nil
	}
	record, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": target, "workspaceGroupId": bson.M{"$in": bson.A{nil, viewer["workspaceGroupId"]}}}))
	if err != nil || record == nil {
		return result, err
	}
	user := *record
	actor := text(viewer, "userId")
	owner, friend := target == actor, false
	if !owner && actor != "" {
		friend, err = (accounts.FriendshipFacts{DB: db}).PairExists(ctx, target, actor)
		if err != nil {
			return nil, err
		}
	}
	// Filter this response only. Never persist the viewer-specific profile.
	hidden := map[string]bool{}
	fields := []string{}
	for _, raw := range list(user["profileDetails"]) {
		g := doc(raw)
		if g == nil {
			continue
		}
		rows := bson.A{}
		for _, r := range list(g["rows"]) {
			row := doc(r)
			if row == nil {
				continue
			}
			k := text(row, "labelKey")
			selectable := strings.HasPrefix(k, "profile.details.") || k == "profile.profession" || k == "profile.experience.workplace" || k == "profile.experience.school"
			if !selectable || owner || row["privacy"] == "Public" || friend && row["privacy"] == "Friends" {
				rows = append(rows, row)
			} else if !hidden[k] {
				fields = append(fields, k)
				hidden[k] = true
			}
		}
		g["rows"] = rows
	}
	value := GameCard(user)
	value["interfaceMode"] = user["interfaceMode"]
	value["notificationPreferences"] = bson.M{"muted": doc(user["notificationPreferences"])["muted"] == true}
	value["impressions"], err = impressions(ctx, db, user)
	if err != nil {
		return nil, err
	}
	entries, err := Experiences(ctx, db, target)
	if err != nil {
		return nil, err
	}
	result["user"], result["hiddenFields"] = value, fields
	result["experiences"] = slices.DeleteFunc(entries, func(v any) bool {
		kind := text(doc(v), "type")
		return kind == "Workspace" && hidden["profile.experience.workplace"] || kind == "School" && hidden["profile.experience.school"]
	})
	return result, nil
}

func chatContact(peer bson.M, requested string, decided *string) dto.NavigatorContact {
	id := text(peer, "userId")
	updated := requested
	if decided != nil {
		updated = *decided
	}
	images := list(peer["images"])
	var image string
	if len(images) > 0 {
		image, _ = images[0].(string)
	}
	gender := "man"
	if text(peer, "gender") == "woman" {
		gender = "woman"
	}
	return dto.NavigatorContact{ID: id, UserID: id, Name: cmp.Or(text(peer, "name"), "Contact"), Initials: text(peer, "initials"), Gender: gender, City: text(peer, "city"), AvatarURL: image, CreatedAtISO: requested, UpdatedAtISO: updated, Methods: []dto.NavigatorContactMethod{}}
}

func contactUsers(ctx context.Context, db *mongo.Database, ids []string) (map[string]bson.M, error) {
	rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": util.DistinctIDs(ids)}}, options.Find().SetProjection(bson.M{"userId": 1, "workspaceGroupId": 1, "profileStatus": 1, "deletedAtIso": 1, "initials": 1, "name": 1, "gender": 1, "city": 1, "images": 1, "contactRequestsPending": 1}))
	users := map[string]bson.M{}
	for _, row := range rows {
		users[text(row, "userId")] = row
	}
	return users, err
}
func availablePeer(owner, peer bson.M) bool {
	return owner != nil && peer != nil && text(peer, "deletedAtIso") == "" && !strings.EqualFold(text(peer, "profileStatus"), "deleted") && owner["workspaceGroupId"] == peer["workspaceGroupId"]
}

func ChatAccessSnapshot(ctx context.Context, db *mongo.Database, id string) (dto.ContactChatAccessSnapshot, int) {
	result := dto.ContactChatAccessSnapshot{Records: []dto.ContactChatAccess{}}
	if id == "" || id == "anonymousUser" {
		return result, 401
	}
	records, err := (chat.Permissions{DB: db}).ForUser(ctx, id)
	if err != nil {
		return result, 503
	}
	ids := []string{id}
	for _, r := range records {
		ids = append(ids, r.LeftUserID, r.RightUserID)
	}
	users, err := contactUsers(ctx, db, ids)
	if err != nil {
		return result, 503
	}
	owner := users[id]
	for _, r := range records {
		peer := users[r.LeftUserID]
		if r.LeftUserID == id {
			peer = users[r.RightUserID]
		}
		if !availablePeer(owner, peer) {
			continue
		}
		result.Records = append(result.Records, dto.ContactChatAccess{ID: string(r.ID), RequestedBy: r.RequestedBy, Status: r.Status, RequestedAtISO: r.RequestedAtISO, DecidedAtISO: r.DecidedAtISO, Version: r.Version, Contact: chatContact(peer, r.RequestedAtISO, r.DecidedAtISO)})
	}
	slices.SortStableFunc(result.Records, func(a, b dto.ContactChatAccess) int { return strings.Compare(b.RequestedAtISO, a.RequestedAtISO) })
	result.PendingCount = accounts.Count(owner["contactRequestsPending"])
	result.Contacts, err = NavigatorContacts(ctx, db, id)
	if err != nil {
		return result, 503
	}
	return result, 200
}
