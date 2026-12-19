package service

import (
	"context"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func calendarRecords(ctx context.Context, db *mongo.Database, col, key string, ids map[string]bool, projection bson.M) (map[string]bson.M, error) {
	out := map[string]bson.M{}
	if len(ids) == 0 {
		return out, nil
	}
	values := bson.A{}
	for id := range ids {
		if key == "_id" {
			values = append(values, store.MongoID(id))
		} else {
			values = append(values, id)
		}
	}
	rows, err := store.Find[bson.M](ctx, db.Collection(col), bson.M{key: bson.M{"$in": values}}, options.Find().SetProjection(projection))
	for _, r := range rows {
		id := text(r, key)
		if key == "_id" {
			id = documentID(r)
		}
		out[id] = r
	}
	return out, err
}

func ProviderAgenda(ctx context.Context, db *mongo.Database, actor, start, end string) ([]bson.M, int) {
	from, to, ok := appointmentRange(&start, &end, time.Now())
	if !ok {
		return nil, 400
	}
	cal, err := providerCalendar(ctx, db, actor)
	if err != nil {
		return nil, 503
	}
	bounds := serviceOccurrence{start: from, end: to}
	caseIDs, serviceIDs, customers := map[string]bool{}, map[string]bool{}, map[string]bool{}
	for _, a := range cal.Appointments {
		if a.Status == "booked" && bounds.overlaps(a) {
			caseIDs[a.CaseID] = true
			serviceIDs[a.ServiceID] = true
			customers[a.CustomerAccountID] = true
		}
	}
	fields := bson.M{"title": 1, "caseType": 1, "status": 1, "baseGroupId": 1, "participantAccountIds": 1, "support": 1, "memberStates": 1}
	records, err := calendarRecords(ctx, db, cases, "_id", caseIDs, fields)
	if err != nil {
		return nil, 503
	}
	services, err := calendarRecords(ctx, db, offerings, "_id", serviceIDs, bson.M{"title": 1})
	if err != nil {
		return nil, 503
	}
	people, err := calendarRecords(ctx, db, "users", "userId", customers, bson.M{"userId": 1, "name": 1})
	if err != nil {
		return nil, 503
	}
	type entry struct {
		start string
		item  bson.M
	}
	entries := []entry{}
	for _, a := range cal.Appointments {
		row := records[a.CaseID]
		if a.Status != "booked" || row == nil || !bounds.overlaps(a) {
			continue
		}
		if active, _ := caseConversation(row).Participation(actor); !active {
			continue
		}
		item := bson.M{"appointment": a, "caseTitle": row["title"], "serviceTitle": text(services[a.ServiceID], "title"), "customerName": text(people[a.CustomerAccountID], "name"), "caseId": a.CaseID, "task": nil, "caseType": row["caseType"], "caseStatus": row["status"]}
		entries = append(entries, entry{a.StartAtISO, item})
	}
	lo, hi := util.ISO(from), util.ISO(to)
	taskFilter := bson.M{"assigneeAccountIds": actor, "startAtIso": bson.M{"$lt": hi}, "$or": bson.A{bson.M{"endAtIso": bson.M{"$gt": lo}}, bson.M{"endAtIso": nil, "startAtIso": bson.M{"$gte": lo}}}}
	filter := bson.M{"baseGroupId": groups.BaseIDs[1], "participantAccountIds": actor, "status": bson.M{"$nin": bson.A{"cancelled", "trash"}}, "boardTasks": bson.M{"$elemMatch": taskFilter}}
	fields["boardTasks"] = 1
	assigned, err := store.Find[bson.M](ctx, db.Collection(cases), filter, options.Find().SetProjection(fields))
	if err != nil {
		return nil, 503
	}
	for _, row := range assigned {
		if active, _ := caseConversation(row).Participation(actor); !active {
			continue
		}
		for _, task := range caseTasks(row) {
			if task["status"] == "deleted" || !slices.Contains(accounts.ProfileStrings(task["assigneeAccountIds"]), actor) {
				continue
			}
			at := text(task, "startAtIso")
			first, last := util.ParseExactInstant(at), util.ParseExactInstant(text(task, "endAtIso"))
			if first == nil || !first.Before(to) || first.Before(from) && (last == nil || !last.After(from)) {
				continue
			}
			item := bson.M{"appointment": nil, "caseTitle": row["title"], "serviceTitle": task["title"], "customerName": "", "caseId": documentID(row), "task": task, "caseType": row["caseType"], "caseStatus": row["status"]}
			entries = append(entries, entry{at, item})
		}
	}
	slices.SortStableFunc(entries, func(a, b entry) int { return strings.Compare(a.start, b.start) })
	result := make([]bson.M, len(entries))
	for i, e := range entries {
		result[i] = e.item
	}
	return result, 200
}
