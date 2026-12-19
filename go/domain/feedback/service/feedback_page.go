package service

import (
	"cmp"
	"context"
	"slices"
	"strings"
	"unicode/utf16"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

type PageQuery struct {
	Filter     string `json:"filter"`
	Page       int32  `json:"page"`
	PageSize   int32  `json:"pageSize"`
	CampaignID string `json:"campaignId"`
}

type stateSnapshot struct {
	Cards     map[string]bool   `json:"submittedCardsById"`
	Answers   map[string]bson.M `json:"submittedAnswersByCardId"`
	Submitted map[string]string `json:"submittedEventsById"`
	Removed   map[string]bool   `json:"removedEventsById"`
	RemovedAt map[string]string `json:"removedEventDatesById"`
	Notes     map[string]string `json:"organizerNotesByEventId"`
}

func snapshot(rows []bson.M) stateSnapshot {
	s := stateSnapshot{map[string]bool{}, map[string]bson.M{}, map[string]string{}, map[string]bool{}, map[string]string{}, map[string]string{}}
	for _, row := range rows {
		id := text(row, "eventId")
		if id == "" {
			continue
		}
		if row["removed"] == true {
			s.Removed[id] = true
			if value := text(row, "removedAtIso"); value != "" {
				s.RemovedAt[id] = value
			}
		}
		if value := text(row, "submittedAtIso"); value != "" {
			s.Submitted[id] = value
		}
		if value := text(row, "organizerNote"); value != "" {
			s.Notes[id] = value
		}
		cards, _ := row["answersByCardId"].(bson.M)
		for key, v := range cards {
			if answer, ok := v.(bson.M); ok {
				s.Cards[key] = true
				s.Answers[key] = answer
			}
		}
	}
	return s
}

type pageItem struct {
	ID         string `json:"eventId"`
	Title      string `json:"title"`
	Subtitle   string `json:"subtitle"`
	Timeframe  string `json:"timeframe"`
	ImageURL   string `json:"imageUrl"`
	Start      int64  `json:"startAtMs"`
	Pending    int    `json:"pendingCards"`
	Total      int    `json:"totalCards"`
	Removed    bool   `json:"isRemoved"`
	Feedbacked bool   `json:"isFeedbacked"`
	FeedbackAt *int64 `json:"feedbackedAtMs"`
	RemovedAt  *int64 `json:"removedAtMs"`
	Own        bool   `json:"isOwnEvent"`
}

func millis(iso string) *int64 {
	if t := util.ParseExactInstant(iso); t != nil {
		ms := t.UnixMilli()
		return &ms
	}
	return nil
}
func latest(entries []bson.M) *int64 {
	var last *int64
	for _, entry := range entries {
		stamp := millis(text(entry, "updatedAtIso"))
		if stamp == nil {
			stamp = millis(text(entry, "submittedAtIso"))
		}
		if stamp == nil {
			answers, _ := entry["answers"].([]bson.M)
			for _, answer := range answers {
				stamp = millis(text(answer, "submittedAtIso"))
				if stamp != nil {
					break
				}
			}
		}
		if stamp != nil && *stamp > 0 && (last == nil || *stamp > *last) {
			last = stamp
		}
	}
	return last
}
func newPageItem(event bson.M) pageItem {
	row := pageItem{ID: text(event, "sourceId"), Title: text(event, "title"), Subtitle: text(event, "subtitle"), Timeframe: text(event, "timeframe"), ImageURL: text(event, "imageUrl")}
	if start := millis(text(event, "startAtIso")); start != nil {
		row.Start = *start
	}
	return row
}
func (item pageItem) date(filter string) int64 {
	if filter == "removed" && item.RemovedAt != nil && *item.RemovedAt > 0 {
		return *item.RemovedAt
	}
	if (filter == "feedbacked" || filter == "removed") && item.FeedbackAt != nil && *item.FeedbackAt > 0 {
		return *item.FeedbackAt
	}
	return max(0, item.Start)
}
func utf16Order(a, b string) int {
	return slices.Compare(utf16.Encode([]rune(a)), utf16.Encode([]rune(b)))
}
func orderItems(items []pageItem, filter string) {
	recent := filter == "feedbacked" || filter == "removed"
	slices.SortStableFunc(items, func(a, b pageItem) int {
		x, y := a.date(filter), b.date(filter)
		if (x == 0) != (y == 0) {
			return cmp.Compare(y, x)
		}
		if recent {
			x, y = y, x
		}
		if x != y {
			return cmp.Compare(x, y)
		}
		byTitle := utf16Order(a.Title, b.Title)
		if recent {
			return -byTitle
		}
		if byTitle != 0 || filter != "own-events" {
			return byTitle
		}
		if a.Total != b.Total {
			return cmp.Compare(b.Total, a.Total)
		}
		if a.FeedbackAt == nil || b.FeedbackAt == nil {
			return cmp.Compare(boolInt(b.FeedbackAt != nil), boolInt(a.FeedbackAt != nil))
		}
		return cmp.Compare(*b.FeedbackAt, *a.FeedbackAt)
	})
}
func boolInt(v bool) int {
	if v {
		return 1
	}
	return 0
}

func Page(ctx context.Context, db *mongo.Database, profile bson.M, q PageQuery) (bson.M, int) {
	uid := text(profile, "userId")
	filter := strings.TrimSpace(q.Filter)
	switch filter {
	case "feedbacked", "own-events", "removed":
	default:
		filter = "pending"
	}
	candidates, err := feedbackEvents(ctx, db, uid, false, q.CampaignID, "")
	if err != nil {
		return nil, 503
	}
	owned, err := feedbackEvents(ctx, db, uid, true, q.CampaignID, "")
	if err != nil {
		return nil, 503
	}
	cards, err := cardsByEvent(ctx, db, profile, candidates)
	if err != nil {
		return nil, 503
	}
	rows, err := QueryStates(ctx, db, uid)
	if err != nil {
		return nil, 503
	}
	state := snapshot(rows)
	received, err := receivedByEvent(ctx, db, uid, owned)
	if err != nil {
		return nil, 503
	}
	byEvent := map[string][]bson.M{}
	for _, event := range received {
		byEvent[text(event, "eventId")], _ = event["entries"].([]bson.M)
	}
	all, organizer, filtered := []pageItem{}, []pageItem{}, []pageItem{}
	for _, event := range candidates {
		row := newPageItem(event)
		list := cards[row.ID]
		if len(list) == 0 {
			continue
		}
		row.Total = len(list)
		if state.Submitted[row.ID] == "" {
			for _, card := range list {
				if !state.Cards[text(card, "id")] {
					row.Pending++
				}
			}
		}
		row.Removed = state.Removed[row.ID]
		row.Feedbacked = !row.Removed && row.Pending == 0
		row.FeedbackAt = millis(state.Submitted[row.ID])
		row.RemovedAt = millis(state.RemovedAt[row.ID])
		all = append(all, row)
	}
	orderItems(all, "pending")
	for _, row := range all {
		if filter == "pending" && !row.Removed && row.Pending > 0 || filter == "feedbacked" && row.Feedbacked || filter == "removed" && row.Removed {
			filtered = append(filtered, row)
		}
	}
	for _, event := range owned {
		row := newPageItem(event)
		entries := byEvent[row.ID]
		row.Total, row.Pending, row.Own, row.FeedbackAt = len(entries), len(entries), true, latest(entries)
		organizer = append(organizer, row)
	}
	orderItems(organizer, "own-events")
	if filter == "own-events" {
		filtered = organizer
	} else if filter != "pending" {
		orderItems(filtered, filter)
	}
	size := int(min(50, max(1, q.PageSize)))
	offset := int64(max(0, q.Page)) * int64(size)
	start := int(min(int64(len(filtered)), offset))
	end := min(len(filtered), start+size)
	evaluationItems, counts, total, status := evaluationWindow(ctx, db, profile, q.CampaignID, filter, max(0, offset-int64(len(filtered))), size-(end-start))
	if status != 0 {
		return nil, status
	}
	activities, _ := profile["activities"].(bson.M)
	feedback, _ := activities["feedbackCounts"].(bson.M)
	return bson.M{"items": filtered[start:end], "total": len(filtered) + total, "allItems": all, "organizerItems": organizer, "receivedEvents": received, "state": state, "counts": accounts.Counters(feedback, "ownEvents pending feedbacked removed"), "evaluations": evaluationItems, "evaluationCounts": counts}, 200
}
