package service

import (
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"

	"github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
)

func SyncTickets(rows []bson.M, query dto.TicketSync) bson.M {
	limit := 18
	if query.Limit != nil {
		limit = min(100, max(1, *query.Limit))
	}
	identity := func(row bson.M) string { return text(row, "type") + ":" + text(row, "id") }
	tail := strings.TrimSpace(query.LoadedTail.ID)
	loaded := 0
	current := map[string]bson.M{}
	for i, row := range rows {
		id := identity(row)
		current[id] = row
		if id == tail {
			loaded = i + 1
		}
	}
	ids := []string{}
	known := map[string]string{}
	for _, v := range query.KnownItems {
		id := strings.TrimSpace(v.ID)
		if id == "" {
			continue
		}
		if _, ok := known[id]; !ok {
			ids = append(ids, id)
		}
		known[id] = strings.TrimSpace(v.Revision)
	}
	removed := []string{}
	changed := []bson.M{}
	for _, id := range ids {
		row := current[id]
		if row == nil {
			removed = append(removed, id)
		} else if text(row, "revision") != known[id] {
			changed = append(changed, row)
		}
	}
	for _, row := range rows[:min(len(rows), max(loaded, len(ids))+limit)] {
		if _, ok := known[identity(row)]; !ok {
			changed = append(changed, row)
		}
	}
	return bson.M{"upserts": changed, "removedIds": removed, "total": len(rows)}
}
