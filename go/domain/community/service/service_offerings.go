package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	profile "github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	ratings "github.com/fssrepository/myscoutee-server/go/domain/affinity/api"
	"github.com/fssrepository/myscoutee-server/go/domain/community/dto"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"math"
	"slices"
	"strconv"
	"strings"
)

func VisibleOfferingMetadata(ctx context.Context, db *mongo.Database, actor string, ids []string) (map[string]bson.M, error) {
	out := map[string]bson.M{}
	if len(ids) == 0 {
		return out, nil
	}
	keys := make([]store.MongoID, len(ids))
	for i, id := range ids {
		keys[i] = store.MongoID(id)
	}
	filter := bson.M{"_id": bson.M{"$in": keys}, "baseGroupId": groups.BaseIDs[1], "$or": bson.A{bson.M{"status": "published"}, bson.M{"ownerAccountId": actor}, bson.M{"staffAccountIds": actor}}}
	rows, err := store.Find[bson.M](ctx, db.Collection("serviceOfferings"), filter, options.Find().SetProjection(bson.M{"title": 1, "imageUrls": 1}))
	if err != nil {
		return nil, err
	}
	for _, row := range rows {
		out[documentID(row)] = row
	}
	return out, nil
}

const offerings = "serviceOfferings"

type OfferingQuery struct {
	Scope, Status, Category, Search, Cursor string
	MaxDistanceKm                           *float64
	ServiceIDs                              []string
	Size                                    int
}

func validDistance(d *float64) bool { return d == nil || *d >= 1 && *d <= 20000 }
func inactive(p bson.M) bool {
	return p == nil || slices.Contains([]string{"inactive", "blocked", "deleted"}, text(p, "profileStatus"))
}
func discoveryProfiles(ctx context.Context, db *mongo.Database, ids []string) (map[string]bson.M, error) {
	fields := bson.M{"userId": 1, "accountUserId": 1, "name": 1, "images": bson.M{"$slice": 1}, "profileStatus": 1, "locationCoordinates": 1, "languages": 1}
	rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"workspaceGroupId": groups.BaseIDs[1], "accountUserId": bson.M{"$in": ids}}, options.Find().SetProjection(fields))
	profiles := map[string]bson.M{}
	for _, p := range rows {
		profiles[text(p, "accountUserId")] = p
	}
	return profiles, err
}
func offeringItem(service dto.ServiceOffering, actor string, owner bson.M, distance any, rating float64) bson.M {
	var avatar any
	if images, ok := owner["images"].(bson.A); ok && len(images) > 0 {
		avatar = images[0]
	}
	return bson.M{"service": service, "ownerUserId": owner["userId"], "ownerName": owner["name"], "ownerAvatarUrl": avatar, "viewerRating": rating, "distanceKm": distance, "canManage": actor == service.OwnerAccountID}
}
func visibleOffering(ctx context.Context, db *mongo.Database, actor, id string) (*dto.ServiceOffering, int) {
	row, err := store.One[dto.ServiceOffering](db.Collection(offerings).FindOne(ctx, bson.M{"_id": store.MongoID(id), "baseGroupId": groups.BaseIDs[1], "$or": bson.A{bson.M{"status": "published"}, bson.M{"ownerAccountId": actor}}}))
	if err != nil {
		return nil, 503
	}
	if row == nil {
		return nil, 404
	}
	return row, 200
}
func OfferingDetail(ctx context.Context, db *mongo.Database, actor, id string) (bson.M, int) {
	row, status := visibleOffering(ctx, db, actor, id)
	if status != 200 {
		return nil, status
	}
	profiles, err := discoveryProfiles(ctx, db, []string{actor, row.OwnerAccountID})
	if err != nil {
		return nil, 503
	}
	viewer, owner := profiles[actor], profiles[row.OwnerAccountID]
	if viewer == nil || owner == nil || actor != row.OwnerAccountID && inactive(owner) {
		return nil, 404
	}
	uid := text(owner, "userId")
	scores, err := ratings.ScoresGiven(ctx, db, text(viewer, "userId"), []string{uid})
	if err != nil {
		return nil, 503
	}
	return offeringItem(*row, actor, owner, profile.Distance(owner, viewer), scores[uid]), 200
}

type offeringMatch struct {
	id, updated, owner string
	distance           any
}

func distanceOrder(d any) float64 {
	if n, ok := d.(float64); ok {
		return n
	}
	return math.Inf(1)
}
func OfferingsPage(ctx context.Context, db *mongo.Database, actor string, q OfferingQuery) (bson.M, int) {
	page, size, valid := casePage(q.Cursor, q.Size)
	if !valid || len(q.ServiceIDs) > 100 || !slices.Contains([]string{"own", "all", "discover"}, q.Scope) || !slices.Contains([]string{"draft", "published", "trash"}, q.Status) || !validDistance(q.MaxDistanceKm) {
		return nil, 400
	}
	filter := bson.M{"baseGroupId": groups.BaseIDs[1], "status": "published"}
	if q.Scope == "own" {
		filter["status"], filter["ownerAccountId"] = q.Status, actor
	}
	if q.Scope == "discover" {
		filter["ownerAccountId"] = bson.M{"$ne": actor}
	}
	if strings.TrimSpace(q.Category) != "" {
		filter["category"] = q.Category
	}
	if q.ServiceIDs != nil {
		keys := make([]store.MongoID, len(q.ServiceIDs))
		for i, id := range q.ServiceIDs {
			keys[i] = store.MongoID(id)
		}
		filter["_id"] = bson.M{"$in": keys}
	}
	// Avoid materializing pricing and slot definitions before the distance sort.
	projection := bson.M{"ownerAccountId": 1, "updatedAtIso": 1}
	if q.Scope == "discover" {
		projection["maxDistanceKm"], projection["languages"] = 1, 1
	}
	needle := strings.ToLower(strings.TrimSpace(q.Search))
	if needle != "" {
		projection["title"], projection["description"] = 1, 1
	}
	candidates, err := store.Find[dto.ServiceOffering](ctx, db.Collection(offerings), filter, options.Find().SetProjection(projection))
	if err != nil {
		return nil, 503
	}
	ids := []string{actor}
	seen := map[string]bool{actor: true}
	candidates = slices.DeleteFunc(candidates, func(v dto.ServiceOffering) bool {
		if v.ID == nil || needle != "" && (v.Title == nil || v.Description == nil || !strings.Contains(strings.ToLower(*v.Title+"\n"+*v.Description), needle)) {
			return true
		}
		if !seen[v.OwnerAccountID] {
			seen[v.OwnerAccountID] = true
			ids = append(ids, v.OwnerAccountID)
		}
		return false
	})
	profiles, err := discoveryProfiles(ctx, db, ids)
	if err != nil {
		return nil, 503
	}
	viewer := profiles[actor]
	if viewer == nil {
		return nil, 404
	}
	languages := accounts.ProfileStrings(viewer["languages"])
	matches := []offeringMatch{}
	for _, v := range candidates {
		owner := profiles[v.OwnerAccountID]
		if inactive(owner) {
			continue
		}
		d := profile.Distance(owner, viewer)
		if q.MaxDistanceKm != nil && distanceOrder(d) > *q.MaxDistanceKm {
			continue
		}
		if q.Scope == "discover" {
			if v.MaxDistanceKm != nil && distanceOrder(d) > *v.MaxDistanceKm {
				continue
			}
			if len(v.Languages) > 0 && !slices.ContainsFunc(v.Languages, func(l string) bool { return slices.Contains(languages, l) }) {
				continue
			}
		}
		matches = append(matches, offeringMatch{*v.ID, v.UpdatedAtISO, v.OwnerAccountID, d})
	}
	slices.SortFunc(matches, func(a, b offeringMatch) int {
		if q.Scope == "own" {
			return cmp.Or(cmp.Compare(b.updated, a.updated), cmp.Compare(a.id, b.id))
		}
		return cmp.Or(cmp.Compare(distanceOrder(a.distance), distanceOrder(b.distance)), cmp.Compare(a.id, b.id))
	})
	start := min(page*size, len(matches))
	end := min(start+size, len(matches))
	window := matches[start:end]
	items := []bson.M{}
	if len(window) > 0 {
		keys := make([]store.MongoID, 0, len(window))
		owners := make([]string, 0, len(window))
		for _, m := range window {
			keys = append(keys, store.MongoID(m.id))
			owners = append(owners, text(profiles[m.owner], "userId"))
		}
		filter["_id"] = bson.M{"$in": keys}
		rows, err := store.Find[dto.ServiceOffering](ctx, db.Collection(offerings), filter)
		if err != nil {
			return nil, 503
		}
		index := map[string]dto.ServiceOffering{}
		for _, row := range rows {
			if row.ID != nil {
				index[*row.ID] = row
			}
		}
		scores, err := ratings.ScoresGiven(ctx, db, text(viewer, "userId"), owners)
		if err != nil {
			return nil, 503
		}
		for _, m := range window {
			if v, ok := index[m.id]; ok && v.OwnerAccountID == m.owner {
				owner := profiles[m.owner]
				items = append(items, offeringItem(v, actor, owner, m.distance, scores[text(owner, "userId")]))
			}
		}
	}
	var next any
	if end < len(matches) {
		next = strconv.Itoa(page + 1)
	}
	return bson.M{"items": items, "total": len(matches), "nextCursor": next}, 200
}
