package service

import (
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/accounts/repository"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/api"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"strings"
)

type gameStack struct {
	viewer       string
	users        map[string]bson.M
	neighbors    map[string]map[string]bool
	events       map[string]string
	rated, pairs map[string]bool
	latest       map[string]int64
	weights      map[string]float64
}

func gamePair(a, b string) string {
	if a > b {
		a, b = b, a
	}
	return a + ":" + b
}
func gameProjectionCurrent(u bson.M) bool {
	return accounts.Count(u["homeGameRateProjectionVersion"]) == 1 && u["homeGameRatedUserIds"] != nil && u["homeGameRatedPairKeys"] != nil
}
func gameFields(viewer string) bson.M {
	fields := bson.M{"_id": 0}
	for _, key := range strings.Fields("userId status profileStatus operator name age images gender city locationCoordinates affinity height physique languages horoscope traitLabel profileDetails homeGameRateProjectionVersion homeGameLastRateActivityMs initials partitionKey previousProfileStatus deletedAtIso headline about completion birthday statusText hostTier profileFormVersion activities paymentRefundsPending contactRequestsPending") {
		fields[key] = 1
	}
	// Only the viewer's exclusions are needed. For the other profiles preserve just the projection's presence.
	for _, key := range []string{"homeGameRatedUserIds", "homeGameRatedPairKeys"} {
		fields[key] = bson.M{"$cond": bson.A{bson.M{"$eq": bson.A{"$userId", bson.M{"$literal": viewer}}}, "$" + key, bson.M{"$cond": bson.A{bson.M{"$isArray": "$" + key}, true, nil}}}}
	}
	return fields
}
func loadGameStack(ctx context.Context, db *mongo.Database, viewer bson.M, single bool) (*gameStack, error) {
	id := text(viewer, "userId")
	s := &gameStack{viewer: id, users: map[string]bson.M{}, neighbors: map[string]map[string]bool{}, events: map[string]string{}, rated: map[string]bool{}, pairs: map[string]bool{}, latest: map[string]int64{}}
	if id == "" {
		return s, nil
	}
	query := bson.M{"workspaceGroupId": viewer["workspaceGroupId"], "profileStatus": bson.M{"$in": bson.A{"public", "friends only"}}}
	users, err := store.Find[bson.M](ctx, db.Collection("users"), query, options.Find().SetProjection(gameFields(id)))
	if err != nil {
		return nil, err
	}
	ids := make([]string, 0, len(users))
	current := true
	for _, u := range users {
		if !api.ActivityRateVisible(u) {
			continue
		}
		uid := text(u, "userId")
		s.users[uid] = u
		ids = append(ids, uid)
		s.neighbors[uid] = map[string]bool{}
		current = current && gameProjectionCurrent(u)
		s.latest[uid] = int64(decimal(u["homeGameLastRateActivityMs"]))
	}
	if text(s.users[id], "profileStatus") != "public" {
		return s, nil
	}
	edges, err := repository.RelevantFriendships(ctx, db, ids)
	if err != nil {
		return nil, err
	}
	times := map[string]int64{}
	for _, edge := range edges {
		a, b := strings.TrimSpace(edge.LeftUserID), strings.TrimSpace(edge.RightUserID)
		if a == b || s.users[a] == nil || s.users[b] == nil {
			continue
		}
		s.neighbors[a][b] = true
		s.neighbors[b][a] = true
		key := gamePair(a, b)
		var when int64
		if edge.LastMetAt != nil {
			when = edge.LastMetAt.UnixMilli()
		}
		if name := strings.TrimSpace(edge.LastEventName); name != "" && (s.events[key] == "" || when >= times[key]) {
			s.events[key], times[key] = name, when
		}
	}
	if err := s.exclusions(ctx, db); err != nil {
		return nil, err
	}
	if single {
		s.weights, err = affinity.ViewerWeights(ctx, db, id)
		if err != nil {
			return nil, err
		}
		if err = s.activity(ctx, db, ids, current); err != nil {
			return nil, err
		}
	}
	return s, nil
}

func (s *gameStack) exclusions(ctx context.Context, db *mongo.Database) error {
	viewer := s.users[s.viewer]
	if gameProjectionCurrent(viewer) {
		for _, id := range accounts.ProfileStrings(viewer["homeGameRatedUserIds"]) {
			s.rated[id] = true
		}
		for _, pair := range accounts.ProfileStrings(viewer["homeGameRatedPairKeys"]) {
			if a, b, ok := strings.Cut(pair, ":"); ok && a != "" && b != "" {
				s.pairs[gamePair(strings.TrimSpace(a), strings.TrimSpace(b))] = true
			}
		}
		return nil
	}
	q := bson.M{"ownerUserId": s.viewer, "$or": bson.A{bson.M{"met": true}, bson.M{"scoreGiven": bson.M{"$gt": 0}}}}
	rates, err := store.Find[bson.M](ctx, db.Collection("userRates"), q, options.Find().SetProjection(bson.M{"mode": 1, "relatedUserId": 1, "secondaryRelatedUserId": 1}))
	if err != nil {
		return err
	}
	for _, r := range rates {
		a, b := text(r, "relatedUserId"), text(r, "secondaryRelatedUserId")
		if a != "" {
			s.rated[a] = true
		}
		if b != "" {
			s.rated[b] = true
		}
		if text(r, "mode") == "pair" && a != "" && b != "" && a != b {
			s.pairs[gamePair(a, b)] = true
		}
	}
	return nil
}

func (s *gameStack) activity(ctx context.Context, db *mongo.Database, ids []string, current bool) error {
	remember := func(id string, ms int64) {
		if s.users[id] != nil && ms > s.latest[id] {
			s.latest[id] = ms
		}
	}
	scan := func(collection string, query bson.M, keys string, visit func(bson.M)) error {
		fields := bson.M{"_id": 0, "updatedDate": 1, "createdDate": 1}
		for _, key := range strings.Fields(keys) {
			fields[key] = 1
		}
		c, err := db.Collection(collection).Find(ctx, query, options.Find().SetProjection(fields))
		if err != nil {
			return err
		}
		defer c.Close(ctx)
		for c.Next(ctx) {
			var row bson.M
			if err := c.Decode(&row); err != nil {
				return err
			}
			visit(row)
		}
		return c.Err()
	}
	if !current {
		clear(s.latest)
		in := bson.M{"$in": ids}
		query := bson.M{"aggregated": bson.M{"$ne": true}, "$or": bson.A{bson.M{"ownerUserId": in}, bson.M{"relatedUserId": in}, bson.M{"secondaryRelatedUserId": in}}}
		if err := scan("userRates", query, "ownerUserId relatedUserId secondaryRelatedUserId", func(r bson.M) {
			ms := util.SortableDate(util.FirstNonBlank(text(r, "updatedDate"), text(r, "createdDate")))
			for _, k := range []string{"ownerUserId", "relatedUserId", "secondaryRelatedUserId"} {
				remember(text(r, k), ms)
			}
		}); err != nil {
			return err
		}
	}
	found := false
	err := scan("events", bson.M{"acceptedMemberUserIds.0": bson.M{"$exists": true}}, "acceptedMemberUserIds startAtIso endAtIso", func(e bson.M) {
		found = true
		ms := util.SortableDate(util.FirstNonBlank(text(e, "startAtIso"), text(e, "updatedDate"), text(e, "createdDate"), text(e, "endAtIso")))
		for _, id := range accounts.ProfileStrings(e["acceptedMemberUserIds"]) {
			remember(id, ms)
		}
	})
	if found || err != nil {
		return err
	}
	return scan("activityMembers", bson.M{"userId": bson.M{"$in": ids}}, "userId actionAtIso", func(m bson.M) {
		remember(text(m, "userId"), util.SortableDate(util.FirstNonBlank(text(m, "actionAtIso"), text(m, "updatedDate"), text(m, "createdDate"))))
	})
}
