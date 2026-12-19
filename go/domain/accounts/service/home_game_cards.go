package service

import (
	"cmp"
	"context"
	"math"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	distance "github.com/fssrepository/myscoutee-server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

type rankedCard struct {
	card  dto.UserGameSocialCard
	score float64
}

func compareGameCards(a, b rankedCard) int {
	return cmp.Or(cmp.Compare(b.score, a.score), cmp.Compare(a.card.ID, b.card.ID))
}
func gameAffinity(user bson.M) float64 {
	v := decimal(user["affinity"])
	if math.IsInf(v, 0) || math.IsNaN(v) {
		return 0
	}
	return max(0, v)
}
func gameDistance(a, b bson.M) float64 {
	meters, ok := distance.HaversineMeters(a, b)
	if !ok {
		return 0
	}
	return 120000 * (1 - min(12, math.Floor(meters/5000))/12)
}
func gameSide(u bson.M, event, query string) bool {
	return query == "" || strings.Contains(filterKey(text(u, "name")), query) || strings.Contains(filterKey(text(u, "city")), query) || strings.Contains(filterKey(event), query)
}

func QueryCards(ctx context.Context, db *mongo.Database, viewer bson.M, q dto.UserGameCardsQueryRequest) (dto.UserGameCardsQueryResponse, error) {
	result := dto.UserGameCardsQueryResponse{Users: []bson.M{}, CardUserIDs: []string{}, SocialCards: []dto.UserGameSocialCard{}}
	mode := filterKey(q.Mode)
	excluded := q.ExcludedSocialCardIDs
	switch mode {
	case "outside-network", "separated-friends", "friends-in-common":
	default:
		mode = "single"
		excluded = q.ExcludedCardUserIDs
	}
	s, err := loadGameStack(ctx, db, viewer, mode == "single")
	if err != nil {
		return result, err
	}
	actor := s.users[s.viewer]
	if text(actor, "profileStatus") != "public" {
		return result, nil
	}
	filters := q.FilterPreferences
	if mode == "single" && filters == nil {
		filters, err = preferences(ctx, db, actor)
		if err != nil {
			return result, err
		}
	}
	skip := map[string]bool{}
	for _, id := range util.DistinctIDs(excluded) {
		skip[id] = true
	}
	size, offset := 10, 0
	if q.PageSize != nil {
		size = int(max(1, min(50, *q.PageSize)))
	}
	if n, err := strconv.ParseInt(strings.TrimSpace(q.Cursor), 10, 32); err == nil && n > 0 && len(skip) == 0 {
		offset = int(n)
	}
	end := offset + size
	unseen := 0
	var cards []rankedCard
	// Count every match but retain only the best candidates through the requested page.
	add := func(card dto.UserGameSocialCard, score float64) {
		result.FilterCount++
		if skip[card.ID] {
			return
		}
		unseen++
		cards = append(cards, rankedCard{card, score})
		if len(cards) >= 2*end {
			slices.SortFunc(cards, compareGameCards)
			clear(cards[end:])
			cards = cards[:end]
		}
	}
	ids := []string{}
	for id, u := range s.users {
		if id == s.viewer {
			continue
		}
		friend := s.neighbors[s.viewer][id]
		if mode == "separated-friends" && !friend || mode != "separated-friends" && (friend || text(u, "profileStatus") != "public") {
			continue
		}
		if matchesGameFilters(u, filters) {
			ids = append(ids, id)
		}
	}
	left, right := filterKey(q.LeftQuery), filterKey(q.RightQuery)
	if mode == "single" || mode == "friends-in-common" {
		s.suggestions(mode, ids, left, right, add)
	} else {
		s.suggestPairs(mode, ids, left, right, add)
	}
	slices.SortFunc(cards, compareGameCards)
	if unseen > end {
		next := strconv.Itoa(end)
		result.NextCursor = &next
	}
	seen := map[string]bool{}
	include := func(id string) {
		if id != "" && !seen[id] {
			seen[id] = true
			result.Users = append(result.Users, GameCard(s.users[id]))
		}
	}
	for i := offset; i < min(end, len(cards)); i++ {
		card := cards[i].card
		include(card.UserID)
		if mode == "single" {
			result.CardUserIDs = append(result.CardUserIDs, card.UserID)
			continue
		}
		if card.SecondaryUserID != nil {
			include(*card.SecondaryUserID)
		}
		if card.BridgeUserID != nil {
			include(*card.BridgeUserID)
		}
		result.SocialCards = append(result.SocialCards, card)
	}
	return result, nil
}

func (s *gameStack) suggestions(mode string, ids []string, left, right string, add func(dto.UserGameSocialCard, float64)) {
	now := time.Now().UnixMilli()
	for _, id := range ids {
		if s.rated[id] {
			continue
		}
		var bridge string
		var count int32
		for friend := range s.neighbors[id] {
			if !s.neighbors[s.viewer][friend] {
				continue
			}
			count++
			if mode == "single" {
				break
			}
			a, b := gameAffinity(s.users[friend]), gameAffinity(s.users[bridge])
			if bridge == "" || a > b || a == b && friend > bridge {
				bridge = friend
			}
		}
		user := s.users[id]
		dist := gameDistance(s.users[s.viewer], user)
		if mode == "single" {
			if count != 0 {
				continue
			}
			score := s.weights[id]*1_000_000 + gameAffinity(user) + dist
			if latest := s.latest[id]; latest > 0 {
				score += 120000 / (1 + float64(max(0, now-latest))/86400000/14)
			}
			add(dto.UserGameSocialCard{ID: id, UserID: id}, score)
			continue
		}
		if count == 0 {
			continue
		}
		event := util.FirstNonBlank(s.events[gamePair(s.viewer, bridge)], s.events[gamePair(id, bridge)], "Friends in common")
		if !gameSide(user, event, left) || !gameSide(s.users[bridge], event, right) {
			continue
		}
		score := float64(count)*1_000_000 + gameAffinity(s.users[bridge]) + dist + gameAffinity(user)
		add(dto.UserGameSocialCard{ID: mode + ":" + s.viewer + ":" + id, UserID: id, SocialContext: &mode, BridgeUserID: &bridge, BridgeCount: &count, EventName: &event}, score)
	}
}

func (s *gameStack) suggestPairs(mode string, ids []string, left, right string, add func(dto.UserGameSocialCard, float64)) {
	dist := map[string]float64{}
	for _, id := range ids {
		dist[id] = gameDistance(s.users[s.viewer], s.users[id])
	}
	slices.SortFunc(ids, func(a, b string) int {
		return cmp.Or(cmp.Compare(gameAffinity(s.users[b]), gameAffinity(s.users[a])), cmp.Compare(a, b))
	})
	for i, first := range ids {
		for _, second := range ids[i+1:] {
			if s.neighbors[first][second] {
				continue
			}
			key := gamePair(first, second)
			if s.pairs[key] {
				continue
			}
			a, b := first, second
			card := dto.UserGameSocialCard{}
			event := ""
			if mode == "separated-friends" {
				count := int32(2)
				event = util.FirstNonBlank(s.events[gamePair(s.viewer, a)], s.events[gamePair(s.viewer, b)], "Separated friends")
				card.BridgeCount, card.SocialContext, card.EventName = &count, &mode, &event
			} else {
				wa, wb := text(s.users[a], "gender") == "woman", text(s.users[b], "gender") == "woman"
				if wb && !wa || wa == wb && a > b {
					a, b = b, a
				}
			}
			if !gameSide(s.users[a], event, left) || !gameSide(s.users[b], event, right) {
				continue
			}
			card.ID, card.UserID, card.SecondaryUserID = mode+":"+s.viewer+":"+key, a, &b
			score := gameDistance(s.users[a], s.users[b]) + (dist[a]+dist[b])/2*0.35 + gameAffinity(s.users[a]) + gameAffinity(s.users[b])
			add(card, score)
		}
	}
}
