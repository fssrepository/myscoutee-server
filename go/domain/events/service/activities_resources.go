package service

import (
	"cmp"
	"context"
	"errors"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/mapper"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"maps"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"
)

var resourceTypes = []string{"Transport", "Accommodation", "Supplies"}

func AuthorizationEventID(owner, sub string) string {
	if sub != "" {
		if i := strings.Index(owner, ":"+sub+":"); i > 0 {
			owner = owner[:i]
		}
	}
	if i := strings.Index(owner, ":slot:"); i > 0 {
		return owner[:i]
	}
	return owner
}

func ScopedAssetRequest(request bson.M, owner, sub string) bool {
	booking, _ := request["booking"].(bson.M)
	booked := field(booking, "eventId")
	if owner == "" || sub == "" || booked == "" || field(booking, "subEventId") != sub {
		return false
	}
	marker := ":" + sub + ":"
	return owner == booked || !strings.Contains(owner, marker) && !strings.Contains(booked, marker) && AuthorizationEventID(owner, sub) == booked
}

func resourceMap(row bson.M, key string) bson.M { m, _ := row[key].(bson.M); return m }

func ReferencedAssetIDs(record bson.M) []string {
	ids := []string{}
	for _, v := range resourceMap(record, "assetAssignmentIds") {
		ids = append(ids, accounts.ProfileStrings(v)...)
	}
	for _, v := range resourceMap(record, "assetSettingsByType") {
		settings, _ := v.(bson.M)
		ids = slices.AppendSeq(ids, maps.Keys(settings))
	}
	ids = slices.AppendSeq(ids, maps.Keys(resourceMap(record, "supplyContributionEntriesByAssetId")))
	return util.DistinctIDs(ids)
}

func filterResourceAssets(record bson.M, keep func(string) bool) {
	assignments, settings, supplies := bson.M{}, bson.M{}, bson.M{}
	for kind, v := range resourceMap(record, "assetAssignmentIds") {
		ids := bson.A{}
		for _, id := range util.DistinctIDs(accounts.ProfileStrings(v)) {
			if keep(id) {
				ids = append(ids, id)
			}
		}
		if len(ids) > 0 {
			assignments[kind] = ids
		}
	}
	for kind, v := range resourceMap(record, "assetSettingsByType") {
		old, _ := v.(bson.M)
		kept := bson.M{}
		for id, setting := range old {
			if keep(id) && setting != nil {
				kept[id] = setting
			}
		}
		if len(kept) > 0 {
			settings[kind] = kept
		}
	}
	for id, v := range resourceMap(record, "supplyContributionEntriesByAssetId") {
		entries, _ := v.(bson.A)
		if keep(id) && len(entries) > 0 {
			supplies[id] = entries
		}
	}
	record["assetAssignmentIds"], record["assetSettingsByType"], record["supplyContributionEntriesByAssetId"] = assignments, settings, supplies
}

// Batch the organizer-only membership lookup for all assets in this record.
func resourceDetails(ctx context.Context, db *mongo.Database, ids []string) (map[string]bson.M, map[[2]string]bool, error) {
	assets := map[string]bson.M{}
	excluded := map[[2]string]bool{}
	if len(ids) == 0 {
		return assets, excluded, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("assets"), bson.M{"assetId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"assetId": 1, "title": 1, "capacityTotal": 1, "ownerUserId": 1, "ownerReleasedAtIso": 1, "status": 1, "requests._id": 1, "requests.id": 1, "requests.userId": 1, "requests.status": 1, "requests.booking.eventId": 1, "requests.booking.subEventId": 1}))
	if err != nil {
		return nil, nil, err
	}
	for _, row := range rows {
		switch NormalizedStatus(field(row, "status")) {
		case "B", "D", "I", "T":
			continue
		}
		assets[field(row, "assetId")] = row
	}
	members, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "asset", "ownerId": bson.M{"$in": ids}, "organizerOnly": true, "status": bson.M{"$ne": "D"}}, options.Find().SetProjection(bson.M{"ownerId": 1, "userId": 1}))
	if err != nil {
		return nil, nil, err
	}
	for _, m := range members {
		excluded[[2]string{field(m, "ownerId"), field(m, "userId")}] = true
	}
	return assets, excluded, nil
}

func resourceMetrics(record bson.M, assets map[string]bson.M, excluded map[[2]string]bool) bson.M {
	metrics := bson.M{}
	owner, sub := field(record, "ownerId"), field(record, "subEventId")
	for _, kind := range resourceTypes {
		settings := resourceMap(resourceMap(record, "assetSettingsByType"), kind)
		ids := util.DistinctIDs(accounts.ProfileStrings(resourceMap(record, "assetAssignmentIds")[kind]))
		if len(ids) == 0 {
			ids = slices.Collect(maps.Keys(settings))
		}
		accepted, pending, minimum, maximum := 0, 0, 0, 0
		for _, id := range ids {
			setting, asset := resourceMap(settings, id), assets[id]
			minimum += accounts.Count(setting["capacityMin"])
			capacity := asset["capacityTotal"]
			if capacity == nil {
				capacity = setting["capacityMax"]
			}
			maximum += accounts.Count(capacity) * max(1, accounts.Count(setting["quantity"]))
			if kind == "Supplies" {
				continue
			}
			manager := field(setting, "addedByUserId")
			managerPresent := false
			states := map[string]bool{}
			requests, _ := asset["requests"].(bson.A)
			for _, v := range requests {
				req, _ := v.(bson.M)
				if !ScopedAssetRequest(req, owner, sub) {
					continue
				}
				status, uid := strings.ToLower(field(req, "status")), field(req, "userId")
				if status != "pending" && status != "accepted" {
					continue
				}
				if uid == manager {
					managerPresent = true
				}
				if status == "accepted" && excluded[[2]string{id, uid}] {
					continue
				}
				identity := cmp.Or(memberID(req), field(req, "id"), uid)
				if identity != "" {
					states[identity] = states[identity] || status == "accepted"
				}
			}
			for _, ok := range states {
				if ok {
					accepted++
				} else {
					pending++
				}
			}
			if manager != "" && !managerPresent && !excluded[[2]string{id, manager}] && manager == field(asset, "ownerUserId") && field(asset, "ownerReleasedAtIso") == "" {
				accepted++
			}
		}
		if kind == "Supplies" {
			for _, items := range resourceMap(record, "supplyContributionEntriesByAssetId") {
				entries, _ := items.(bson.A)
				for _, v := range entries {
					entry, _ := v.(bson.M)
					accepted += accounts.Count(entry["quantity"])
				}
			}
		}
		metrics[kind] = bson.M{"accepted": accepted, "pending": pending, "capacityMin": minimum, "capacityMax": max(minimum, maximum)}
	}
	return metrics
}

// Capacity belongs to an asset, even when several owners reference it.
func aggregateResourceMetrics(records []bson.M) bson.M {
	totals := bson.M{}
	for _, kind := range resourceTypes {
		accepted, pending, minCap, maxCap := 0, 0, 0, 0
		capacities := map[string][2]int{}
		supplies := map[[2]string]int{}
		for _, row := range records {
			m := resourceMap(resourceMap(row, "resourceMetricsByType"), kind)
			accepted += accounts.Count(m["accepted"])
			pending += accounts.Count(m["pending"])
			minimum := accounts.Count(m["capacityMin"])
			minCap += minimum
			maxCap += max(minimum, accounts.Count(m["capacityMax"]))
			settings := resourceMap(resourceMap(row, "assetSettingsByType"), kind)
			for _, id := range accounts.ProfileStrings(resourceMap(row, "assetAssignmentIds")[kind]) {
				s := resourceMap(settings, id)
				c := capacities[id]
				capacities[id] = [2]int{max(c[0], accounts.Count(s["capacityMin"])), max(c[1], accounts.Count(s["capacityMax"])*max(1, accounts.Count(s["quantity"])))}
			}
			if kind == "Supplies" {
				for id, v := range resourceMap(row, "supplyContributionEntriesByAssetId") {
					entries, _ := v.(bson.A)
					for i, v := range entries {
						entry, _ := v.(bson.M)
						if id == "" || entry == nil {
							continue
						}
						key := [2]string{id, cmp.Or(field(entry, "id"), memberID(entry), field(row, "recordId")+":"+strconv.Itoa(i))}
						if _, ok := supplies[key]; !ok {
							supplies[key] = accounts.Count(entry["quantity"])
						}
					}
				}
			}
		}
		if len(capacities) > 0 {
			minCap, maxCap = 0, 0
			for _, c := range capacities {
				minCap += c[0]
				maxCap += c[1]
			}
			if kind == "Supplies" {
				accepted = 0
				for _, q := range supplies {
					accepted += q
				}
			}
		}
		totals[kind] = bson.M{"accepted": accepted, "pending": pending, "capacityMin": minCap, "capacityMax": max(minCap, maxCap)}
	}
	return totals
}

func resourceScope(owner, sub string) bson.M {
	return bson.M{"ownerId": owner, "subEventId": sub, "status": bson.M{"$ne": "D"}}
}

func updateResourceCounters(ctx context.Context, db *mongo.Database, owner, sub string) (bson.M, error) {
	if owner == "" || sub == "" || strings.Contains(owner, ":slot:") || strings.Contains(owner, ":group:") {
		return nil, nil
	}
	records, err := store.Find[bson.M](ctx, db.Collection("activityResources"), resourceScope(owner, sub))
	if err != nil {
		return nil, err
	}
	totals := aggregateResourceMetrics(records)
	fields := bson.M{}
	pending := 0
	for kind, prefix := range map[string]string{"Transport": "cars", "Accommodation": "accommodation", "Supplies": "supplies"} {
		metric := resourceMap(totals, kind)
		pending += accounts.Count(metric["pending"])
		for _, key := range []string{"accepted", "pending", "capacityMin", "capacityMax"} {
			fields[prefix+strings.ToUpper(key[:1])+key[1:]] = metric[key]
		}
	}
	main := sub == "main-event:"+owner
	if !main {
		snapshot, err := memberSnapshot(ctx, db, "subEvent", owner+":"+sub, false)
		if err != nil {
			return nil, err
		}
		fields["membersAccepted"], fields["membersPending"] = snapshot["acceptedMembers"], snapshot["pendingMembers"]
	}
	events := db.Collection("events")
	docs, err := store.Find[bson.M](ctx, events, bson.M{"sourceId": owner}, options.Find().SetProjection(bson.M{"subEvents": 1, "activity": 1}))
	if err != nil {
		return nil, err
	}
	changed := false
	for _, event := range docs {
		items, ok := event["subEvents"].(bson.A)
		if !ok {
			continue
		}
		activity := 0
		matched := false
		filter := bson.M{"_id": event["_id"], "sourceId": owner}
		patch := bson.M{}
		for i, v := range items {
			item, _ := v.(bson.M)
			if item == nil {
				continue
			}
			if field(item, "id") == sub {
				matched = true
				path := "subEvents." + strconv.Itoa(i) + "."
				filter[path+"id"] = sub
				for key, value := range fields {
					patch[path+key] = value
					item[key] = value
				}
			}
			if item["optional"] == true {
				activity += accounts.Count(item["membersPending"])
			}
			for _, key := range []string{"carsPending", "accommodationPending", "suppliesPending", "groupsPending"} {
				activity += accounts.Count(item[key])
			}
		}
		if !matched && main {
			activity += pending
		}
		patch["activity"] = activity
		updated, err := events.UpdateOne(ctx, filter, bson.M{"$set": patch})
		if err != nil {
			return nil, err
		}
		changed = changed || updated.ModifiedCount > 0
	}
	if len(records) == 0 {
		totals = nil
	}
	if changed {
		return totals, refreshEventSlots(ctx, db, owner)
	}
	return totals, nil
}

func ensureResourceMap(record bson.M, key string) bson.M {
	if values := resourceMap(record, key); values != nil {
		return values
	}
	values := bson.M{}
	record[key] = values
	return values
}

func updateGroupMetrics(runtime bson.M, group, owner, actor, now string, next bson.M, markRead bool) bool {
	metrics := ensureResourceMap(runtime, "groupResourceMetricsByAssetOwnerId")
	byOwner := ensureResourceMap(metrics, group)
	previous := resourceMap(byOwner, owner)
	changed := map[string]bool{}
	if next == nil {
		if previous == nil {
			return false
		}
		delete(byOwner, owner)
		if len(byOwner) == 0 {
			delete(metrics, group)
		}
		for key := range previous {
			changed[key] = true
		}
	} else {
		byOwner[owner] = next
		for _, kind := range resourceTypes {
			old, current := resourceMap(previous, kind), resourceMap(next, kind)
			for _, key := range []string{"accepted", "pending", "capacityMin", "capacityMax"} {
				if accounts.Count(old[key]) != accounts.Count(current[key]) {
					changed[kind] = true
					break
				}
			}
		}
	}
	reads := ensureResourceMap(runtime, "groupResourceReadAtByUserId")
	if len(changed) > 0 {
		users := ensureResourceMap(reads, group)
		for uid := range users {
			byType := resourceMap(users, uid)
			for kind := range changed {
				delete(byType, kind)
			}
			if len(byType) == 0 {
				delete(users, uid)
			}
		}
		if markRead && actor != "" && next != nil {
			byType := ensureResourceMap(users, actor)
			for kind := range changed {
				byType[kind] = now
			}
		}
		if len(users) == 0 {
			delete(reads, group)
		}
	}
	return true
}

func stageMetadata(patch, runtime bson.M, root, sub, actor, now string) {
	patch["status"], patch["recordId"] = "A", root+":"+sub
	if field(runtime, "syncKey") == "" {
		patch["syncKey"] = util.UUID()
	}
	patch["createdDate"], patch["createdUser"] = cmp.Or(field(runtime, "createdDate"), now), cmp.Or(field(runtime, "createdUser"), actor)
}

func persistGroupMetrics(ctx context.Context, db *mongo.Database, record bson.M, actor, now string, markRead bool) (bson.M, error) {
	sub, owner := field(record, "subEventId"), field(record, "assetOwnerUserId")
	root, group, found := strings.Cut(field(record, "ownerId"), ":"+sub+":")
	if !found || sub == "" || root == "" || group == "" || owner == "" {
		if field(record, "status") == "D" {
			return nil, nil
		}
		return resourceMap(record, "resourceMetricsByType"), nil
	}
	collection := db.Collection("activitySubEventStageRuntime")
	scope := bson.M{"ownerId": root, "subEventId": sub}
	next := resourceMap(record, "resourceMetricsByType")
	if field(record, "status") == "D" {
		next = nil
	}
	for range 3 {
		var runtime bson.M
		err := collection.FindOne(ctx, scope).Decode(&runtime)
		if errors.Is(err, mongo.ErrNoDocuments) {
			if next == nil {
				return nil, nil
			}
			runtime = bson.M{"_id": bson.NewObjectID(), "ownerId": root, "subEventId": sub}
		} else if err != nil {
			return nil, err
		}
		if !updateGroupMetrics(runtime, group, owner, actor, now, next, markRead) {
			return nil, nil
		}
		patch := bson.M{"groupResourceMetricsByAssetOwnerId": runtime["groupResourceMetricsByAssetOwnerId"], "groupResourceReadAtByUserId": runtime["groupResourceReadAtByUserId"], "updatedUser": actor, "updatedDate": now}
		if next != nil {
			stageMetadata(patch, runtime, root, sub, actor, now)
		}
		if errors.Is(err, mongo.ErrNoDocuments) {
			maps.Copy(runtime, patch)
			if _, err = collection.InsertOne(ctx, runtime); mongo.IsDuplicateKeyError(err) {
				continue
			}
		} else {
			var result *mongo.UpdateResult
			result, err = collection.UpdateOne(ctx, bson.M{"_id": runtime["_id"], "updatedDate": runtime["updatedDate"]}, bson.M{"$set": patch})
			if err == nil && result.MatchedCount == 0 {
				continue
			}
		}
		if err != nil {
			return nil, err
		}
		var totals bson.M
		if next != nil {
			var groups []bson.M
			for _, metrics := range resourceMap(resourceMap(runtime, "groupResourceMetricsByAssetOwnerId"), group) {
				groups = append(groups, bson.M{"resourceMetricsByType": metrics})
			}
			totals = aggregateResourceMetrics(groups)
		}
		return totals, syncTournamentParent(ctx, db, root, sub)
	}
	return nil, errors.New("tournament resource metrics changed concurrently")
}

func saveResourceSnapshot(ctx context.Context, db *mongo.Database, record bson.M, ids []string, actor, now string, deleteEmpty bool) error {
	assets, excluded, err := resourceDetails(ctx, db, ids)
	if err != nil {
		return err
	}
	filterResourceAssets(record, func(id string) bool { return assets[id] != nil })
	_, err = writeResourceSnapshot(ctx, db, record, resourceMetrics(record, assets, excluded), actor, now, deleteEmpty, false)
	return err
}
func writeResourceSnapshot(ctx context.Context, db *mongo.Database, record, metrics bson.M, actor, now string, deleteEmpty, replace bool) (bson.M, error) {
	patch := bson.M{"resourceMetricsByType": metrics, "updatedDate": now, "updatedUser": cmp.Or(actor, field(record, "updatedUser"), field(record, "assetOwnerUserId"))}
	for _, key := range []string{"assetAssignmentIds", "assetSettingsByType", "supplyContributionEntriesByAssetId"} {
		patch[key] = record[key]
	}
	if field(record, "status") == "D" || deleteEmpty && len(ReferencedAssetIDs(record)) == 0 {
		patch["status"] = "D"
	}
	if replace {
		for _, key := range []string{"syncKey", "recordId", "ownerKey", "createdDate", "createdUser"} {
			patch[key] = record[key]
		}
		if patch["status"] == nil {
			patch["status"] = "A"
		}
		patch["updatedUser"] = field(record, "assetOwnerUserId")
	}
	if record["_id"] == nil {
		record["_id"] = bson.NewObjectID()
		maps.Copy(record, patch)
		if _, err := db.Collection("activityResources").InsertOne(ctx, record); err != nil {
			return nil, err
		}
		return persistGroupMetrics(ctx, db, record, actor, now, replace)
	}
	filter := resourceScope(field(record, "ownerId"), field(record, "subEventId"))
	filter["_id"], filter["updatedDate"] = record["_id"], record["updatedDate"]
	result, err := db.Collection("activityResources").UpdateOne(ctx, filter, bson.M{"$set": patch})
	if err != nil {
		return nil, err
	}
	if result.MatchedCount == 0 {
		return nil, errors.New("resource assignment changed concurrently")
	}
	maps.Copy(record, patch)
	return persistGroupMetrics(ctx, db, record, actor, now, replace)
}

func RefreshResourceMetricsForScope(ctx context.Context, db *mongo.Database, owner, sub, actor string) error {
	if owner == "" || sub == "" {
		return nil
	}
	records, err := store.Find[bson.M](ctx, db.Collection("activityResources"), resourceScope(owner, sub))
	if err != nil {
		return err
	}
	now := util.ISO(time.Now())
	for _, record := range records {
		if err := saveResourceSnapshot(ctx, db, record, ReferencedAssetIDs(record), actor, now, false); err != nil {
			return err
		}
	}
	_, err = updateResourceCounters(ctx, db, owner, sub)
	return err
}

func assignmentManager(record bson.M, id, actor string) bool {
	if actor == "" || id == "" {
		return false
	}
	for _, raw := range resourceMap(record, "assetSettingsByType") {
		settings, _ := raw.(bson.M)
		if field(resourceMap(settings, id), "addedByUserId") == actor {
			return true
		}
	}
	return false
}

func RemoveCancelledBorrowAssignment(ctx context.Context, db *mongo.Database, owner, sub, assetID, borrower, actor string) error {
	if assetID == "" || borrower == "" {
		return nil
	}
	records, err := store.Find[bson.M](ctx, db.Collection("activityResources"), resourceScope(owner, sub))
	if err != nil {
		return err
	}
	now := util.ISO(time.Now())
	for _, record := range records {
		if assignmentManager(record, assetID, borrower) {
			ids := slices.DeleteFunc(ReferencedAssetIDs(record), func(id string) bool { return id == assetID })
			if len(ids) == 0 {
				record["status"] = "D"
			}
			if err := saveResourceSnapshot(ctx, db, record, ids, actor, now, false); err != nil {
				return err
			}
		}
	}
	return nil
}

func EventResourceRecords(ctx context.Context, db *mongo.Database, event string) ([]bson.M, error) {
	if event == "" {
		return nil, nil
	}
	return store.Find[bson.M](ctx, db.Collection("activityResources"), runtimeOwnerQuery(event))
}
func runtimeOwnerQuery(event string) bson.M {
	return bson.M{"ownerId": bson.M{"$regex": "^" + regexp.QuoteMeta(event) + "(?:$|:)"}, "status": bson.M{"$ne": "D"}}
}

func supplyManager(entries bson.A, fallback string) string {
	selected := ""
	var oldest int64
	for _, v := range entries {
		entry, _ := v.(bson.M)
		uid := field(entry, "userId")
		if uid == "" {
			continue
		}
		stamp := int64(1<<63 - 1)
		if ts := util.ParseInstant(field(entry, "addedAtIso")); ts != nil {
			stamp = ts.UnixMilli()
		}
		if selected == "" || stamp < oldest || stamp == oldest && uid < selected {
			selected, oldest = uid, stamp
		}
	}
	return cmp.Or(selected, fallback)
}

// A shared supply stays assigned while another contributor can take it over.
func cleanupManagers(record bson.M, users []string) ([]string, bool) {
	assignments := ensureResourceMap(record, "assetAssignmentIds")
	settings := ensureResourceMap(record, "assetSettingsByType")
	supplies := ensureResourceMap(record, "supplyContributionEntriesByAssetId")
	fallback := field(record, "assetOwnerUserId")
	removed := []string{}
	changed := false
	for _, kind := range resourceTypes {
		byID := ensureResourceMap(settings, kind)
		ids := accounts.ProfileStrings(assignments[kind])
		candidates := slices.AppendSeq(slices.Clone(ids), maps.Keys(byID))
		if kind == "Supplies" {
			candidates = slices.AppendSeq(candidates, maps.Keys(supplies))
		}
		for _, id := range util.DistinctIDs(candidates) {
			setting := resourceMap(byID, id)
			manager := cmp.Or(field(setting, "addedByUserId"), fallback)
			if !slices.Contains(users, manager) {
				continue
			}
			changed = true
			if kind == "Supplies" {
				entries, _ := supplies[id].(bson.A)
				remaining := bson.A{}
				total := 0
				for _, v := range entries {
					row, _ := v.(bson.M)
					if n := accounts.Count(row["quantity"]); n > 0 && !slices.Contains(users, field(row, "userId")) {
						remaining = append(remaining, v)
						total += n
					}
				}
				if len(remaining) > 0 {
					if setting == nil {
						setting = bson.M{"capacityMin": 0, "capacityMax": total, "quantity": total}
					}
					setting["addedByUserId"] = supplyManager(remaining, fallback)
					if setting["routes"] == nil {
						setting["routes"] = bson.A{}
					}
					if setting["routeEnabled"] == nil {
						setting["routeEnabled"] = len(util.DistinctIDs(accounts.ProfileStrings(setting["routes"]))) > 0
					}
					if !slices.Contains(ids, id) {
						ids = append(ids, id)
					}
					supplies[id], byID[id] = remaining, setting
					continue
				}
				delete(supplies, id)
			} else {
				removed = append(removed, id)
			}
			delete(byID, id)
			ids = slices.DeleteFunc(ids, func(value string) bool { return value == id })
		}
		if len(byID) == 0 {
			delete(settings, kind)
		}
		if len(ids) == 0 {
			delete(assignments, kind)
		} else {
			values := make(bson.A, len(ids))
			for i, id := range ids {
				values[i] = id
			}
			assignments[kind] = values
		}
	}
	return util.DistinctIDs(removed), changed
}

func CleanupManagedResources(ctx context.Context, db *mongo.Database, record bson.M, users []string, actor, now string, outbox notify.NotificationDelivery) ([]string, bool, error) {
	before := maps.Clone(resourceMap(record, "assetAssignmentIds"))
	removed, changed := cleanupManagers(record, users)
	if !changed {
		return nil, false, nil
	}
	if err := saveResourceSnapshot(ctx, db, record, ReferencedAssetIDs(record), actor, now, true); err != nil {
		return nil, false, err
	}
	return removed, true, notifyAssignmentRemovals(ctx, db, outbox, record, before, actor, now)
}

func resourceMemberOwner(ctx context.Context, db *mongo.Database, owner, sub string) (string, string, error) {
	kind, id := "event", AuthorizationEventID(owner, sub)
	if root, group, found := strings.Cut(owner, ":"+sub+":"); found && root != "" && group != "" {
		kind, id = "group", group
		for _, candidate := range [][2]string{{"event", "random-room:" + owner}, {"group", owner}} {
			err := db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": candidate[0], "ownerId": candidate[1]}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
			if err == nil {
				kind, id = candidate[0], candidate[1]
				break
			}
			if !errors.Is(err, mongo.ErrNoDocuments) {
				return "", "", err
			}
		}
	}
	return kind, id, nil
}

func resourceParticipants(ctx context.Context, db *mongo.Database, owner, sub string) ([]string, error) {
	kind, id, err := resourceMemberOwner(ctx, db, owner, sub)
	if err != nil {
		return nil, err
	}
	snapshot, err := memberSnapshot(ctx, db, kind, id, false)
	if err != nil {
		return nil, err
	}
	users, _ := snapshot["acceptedMemberUserIds"].([]string)
	return users, nil
}

func resourceManager(record bson.M, kind, id string) string {
	group := resourceMap(resourceMap(record, "assetSettingsByType"), kind)
	return cmp.Or(field(resourceMap(group, id), "addedByUserId"), field(record, "assetOwnerUserId"))
}

// Automatic cleanup can transfer an assignment. A replacement must preserve its manager.
func assignmentRemovals(record, before, previous bson.M) ([][2]string, bool) {
	var removed [][2]string
	for _, kind := range resourceTypes {
		kept := accounts.ProfileStrings(resourceMap(record, "assetAssignmentIds")[kind])
		for _, id := range util.DistinctIDs(accounts.ProfileStrings(before[kind])) {
			if !slices.Contains(kept, id) {
				removed = append(removed, [2]string{id, kind})
			} else if previous != nil && resourceManager(previous, kind, id) != resourceManager(record, kind, id) {
				return nil, false
			}
		}
	}
	return removed, true
}

func resourceEvent(ctx context.Context, db *mongo.Database, eventID string) (bson.M, error) {
	var event bson.M
	err := db.Collection("events").FindOne(ctx, bson.M{"sourceId": eventID}, options.FindOne().SetProjection(bson.M{"title": 1, "imageUrl": 1})).Decode(&event)
	if errors.Is(err, mongo.ErrNoDocuments) {
		return nil, nil
	}
	return event, err
}

func notifyAssignmentRemovals(ctx context.Context, db *mongo.Database, outbox notify.NotificationDelivery, record, before bson.M, actor, now string) error {
	removed, _ := assignmentRemovals(record, before, nil)
	return notifyRemovedAssets(ctx, db, outbox, record, removed, actor, now)
}

func notifyRemovedAssets(ctx context.Context, db *mongo.Database, outbox notify.NotificationDelivery, record bson.M, removed [][2]string, actor, now string) error {
	ids := make([]string, 0, len(removed))
	for _, item := range removed {
		ids = append(ids, item[0])
	}
	if len(ids) == 0 {
		return nil
	}
	assets, _, err := resourceDetails(ctx, db, ids)
	if err != nil {
		return err
	}
	owner, sub := field(record, "ownerId"), field(record, "subEventId")
	eventID := AuthorizationEventID(owner, sub)
	event, err := resourceEvent(ctx, db, eventID)
	if err != nil {
		return err
	}
	participants, err := resourceParticipants(ctx, db, owner, sub)
	if err != nil {
		return err
	}
	participants = append(participants, field(record, "assetOwnerUserId"))
	for _, item := range removed {
		id, kind := item[0], item[1]
		asset := assets[id]
		recipients := slices.Clone(participants)
		requests, _ := asset["requests"].(bson.A)
		for _, v := range requests {
			req, _ := v.(bson.M)
			if ScopedAssetRequest(req, owner, sub) && slices.Contains([]string{"pending", "accepted"}, strings.ToLower(field(req, "status"))) {
				recipients = append(recipients, field(req, "userId"))
			}
		}
		recipients = slices.DeleteFunc(util.DistinctIDs(recipients), func(uid string) bool { return uid == actor })
		if len(recipients) == 0 {
			continue
		}
		title := cmp.Or(field(asset, "title"), "Asset")
		payload := map[string]string{"eventId": eventID, "eventTitle": cmp.Or(field(event, "title"), "Event"), "ownerId": owner, "subEventId": sub, "assetId": id, "assetTitle": title, "resourceType": kind, "removedAtIso": now, "notification_tone": "info"}
		_, err := outbox.Enqueue(ctx, notify.NotificationIntent{Type: "event-asset-assignment-removed", EntityType: "event", EntityID: eventID, RecipientScope: "asset-members", RecipientUserIDs: recipients, Title: "Asset assignment removed", Body: "Assignment ended · " + title, ClickURL: "/game", IconURL: cmp.Or(field(event, "imageUrl"), "/assets/logo/heart.webp"), BadgeURL: "/assets/logo/heart.webp", Tag: "event-asset-assignment-removed-" + owner + "-" + sub + "-" + id + "-" + now, Payload: payload, CreatedUser: actor})
		if err != nil {
			return err
		}
	}
	return nil
}

func RefreshResourceProjections(ctx context.Context, db *mongo.Database, scopes [][2]string) error {
	owners := []string{}
	for _, scope := range scopes {
		if _, err := updateResourceCounters(ctx, db, scope[0], scope[1]); err != nil {
			return err
		}
		owners = append(owners, scope[0])
	}
	for _, owner := range util.DistinctIDs(owners) {
		if err := refreshEventMembers(ctx, db, owner, true); err != nil {
			return err
		}
	}
	return nil
}

func resourceAccess(ctx context.Context, db *mongo.Database, user bson.M, owner, sub string) int {
	if owner == "" || sub == "" {
		return 400
	}
	allowed, err := access.EventMemberAllowed(ctx, db, "resource.assign.subject", AuthorizationEventID(owner, sub), user)
	if err != nil {
		return 503
	}
	if !allowed {
		return 403
	}
	return 200
}

func requireResourceGroupMember(ctx context.Context, db *mongo.Database, owner, sub, uid string) int {
	kind, id, err := resourceMemberOwner(ctx, db, owner, sub)
	if err != nil {
		return 503
	}
	accepted, _, err := access.Participation(ctx, db, kind, id, uid)
	if err != nil {
		return 503
	}
	if !accepted {
		return 403
	}
	return 200
}

func MarkResourceRead(ctx context.Context, db *mongo.Database, user bson.M, q shared.ActivitySubEventResourceReadRequest) (*shared.ActivitySubEventResourceReadReceipt, int) {
	owner, sub, uid := strings.TrimSpace(q.OwnerID), strings.TrimSpace(q.SubEventID), field(user, "userId")
	root, group, found := strings.Cut(owner, ":"+sub+":")
	root, group = strings.TrimSpace(root), strings.TrimSpace(group)
	kind := ""
	for _, k := range resourceTypes {
		if strings.EqualFold(strings.TrimSpace(q.ResourceType), k) {
			kind = k
			break
		}
	}
	if !found || sub == "" || root == "" || group == "" || kind == "" || strings.ContainsAny(group, ".$\x00") || strings.ContainsAny(uid, ".$\x00") {
		return nil, 400
	}
	if uid == "" {
		return nil, 401
	}
	if code := resourceAccess(ctx, db, user, owner, sub); code != 200 {
		return nil, code
	}
	if code := requireResourceGroupMember(ctx, db, owner, sub, uid); code != 200 {
		return nil, code
	}
	now := util.ISO(time.Now())
	key := "groupResourceReadAtByUserId." + group + "." + uid + "." + kind
	result, err := db.Collection("activitySubEventStageRuntime").UpdateOne(ctx, resourceScope(root, sub), bson.M{"$set": bson.M{key: now, "updatedDate": now, "updatedUser": uid}})
	if err != nil {
		return nil, 503
	}
	if result.MatchedCount == 0 {
		return nil, 404
	}
	return &shared.ActivitySubEventResourceReadReceipt{OwnerID: owner, SubEventID: sub, GroupID: group, ResourceType: kind, UserID: uid, ReadAtISO: now}, 200
}

func SupplyContributions(ctx context.Context, db *mongo.Database, user bson.M, owner, sub, asset string, page, size int) (*shared.SubEventSupplyContributionPage, int) {
	result := &shared.SubEventSupplyContributionPage{Items: []shared.SubEventSupplyContributionEntry{}, Page: max(0, page), PageSize: max(1, min(60, size))}
	if asset == "" {
		return result, 200
	}
	if code := resourceAccess(ctx, db, user, owner, sub); code != 200 {
		return nil, code
	}
	records, err := store.Find[bson.M](ctx, db.Collection("activityResources"), resourceScope(owner, sub), options.Find().SetProjection(bson.M{"supplyContributionEntriesByAssetId": 1}))
	if err != nil {
		return nil, 503
	}
	var entries []bson.M
	for _, record := range records {
		values, _ := resourceMap(record, "supplyContributionEntriesByAssetId")[asset].(bson.A)
		for _, raw := range values {
			if entry, ok := raw.(bson.M); ok {
				entries = append(entries, entry)
			}
		}
	}
	slices.SortStableFunc(entries, func(a, b bson.M) int { return strings.Compare(field(b, "addedAtIso"), field(a, "addedAtIso")) })
	result.Total = len(entries)
	start := int(min(int64(result.Total), int64(result.Page)*int64(result.PageSize)))
	entries = entries[start:min(start+result.PageSize, result.Total)]
	ids := make([]string, 0, len(entries))
	for _, entry := range entries {
		ids = append(ids, field(entry, "userId"))
	}
	profiles, err := memberProfiles(ctx, db, ids, bson.M{"name": 1, "initials": 1, "gender": 1, "age": 1, "city": 1})
	if err != nil {
		return nil, 503
	}
	for _, entry := range entries {
		item := mapper.ResourceContribution(entry)
		p := profiles[item.UserID]
		item.Name = new(field(p, "name"))
		item.Initials = new(field(p, "initials"))
		item.Gender = new(field(p, "gender"))
		item.Age = new(accounts.Count(p["age"]))
		item.City = new(field(p, "city"))
		result.Items = append(result.Items, item)
	}
	return result, 200
}

type ReferencedAssets func(context.Context, *mongo.Database, string, []string) ([]assets.AssetDetail, error)

func (load ReferencedAssets) States(ctx context.Context, db *mongo.Database, user bson.M, owner, sub string, assetOwner *string) ([]dto.ActivitySubEventResourceState, int) {
	// A denied assignment leaves the caller's own state empty. Check membership
	// before reading other owners and before returning any existing record.
	own := assetOwner != nil && *assetOwner != "" && *assetOwner == field(user, "userId") && owner != "" && sub != ""
	if !own {
		if code := resourceAccess(ctx, db, user, owner, sub); code != 200 {
			return nil, code
		}
	}
	query := resourceScope(owner, sub)
	if assetOwner != nil {
		if *assetOwner == "" {
			return nil, 200
		}
		query["assetOwnerUserId"] = *assetOwner
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityResources"), query)
	if err != nil {
		return nil, 503
	}
	if own {
		if len(rows) == 0 {
			return nil, 200
		}
		if code := resourceAccess(ctx, db, user, owner, sub); code != 200 {
			return nil, code
		}
	}
	slices.SortStableFunc(rows, func(a, b bson.M) int {
		return strings.Compare(field(a, "assetOwnerUserId"), field(b, "assetOwnerUserId"))
	})
	indices := map[string][]int{}
	for i, row := range rows {
		for _, id := range ReferencedAssetIDs(row) {
			indices[id] = append(indices[id], i)
		}
	}
	details, err := load(ctx, db, field(user, "userId"), slices.Collect(maps.Keys(indices)))
	if err != nil {
		return nil, 503
	}
	cards := make([][]assets.AssetDetail, len(rows))
	for _, d := range details {
		for _, i := range indices[d.ID] {
			cards[i] = append(cards[i], d)
		}
	}
	states := make([]dto.ActivitySubEventResourceState, 0, len(rows))
	for i, row := range rows {
		states = append(states, mapper.ResourceState(row, cards[i]))
	}
	return states, 200
}

func (load ReferencedAssets) Scope(ctx context.Context, db *mongo.Database, user bson.M, owner, sub string) (*dto.ActivitySubEventResourceScope, int) {
	states, code := load.States(ctx, db, user, owner, sub, nil)
	if code != 200 {
		return nil, code
	}
	viewer := field(user, "userId")
	current := mapper.EmptyResourceState(owner, sub, viewer)
	for _, state := range states {
		if state.AssetOwnerUserID == viewer {
			current = state
			break
		}
	}
	return &dto.ActivitySubEventResourceScope{ViewerState: current, VisibleStates: states}, 200
}

type ResourceChanges struct {
	DB             *mongo.Database
	Outbox         notify.NotificationDelivery
	Details        ReferencedAssets
	Assignable     func(context.Context, *mongo.Database, bson.M, string, string, []string) ([]assets.AssetDetail, error)
	DeleteRequests func(ctx context.Context, assetOwner string, ids []string, owner, sub, actor, now string) error
}

func (c ResourceChanges) RemoveAssignment(ctx context.Context, user bson.M, q shared.ActivitySubEventAssetRemovalRequest) (*dto.ActivitySubEventResourceState, error) {
	actor := field(user, "userId")
	owner, sub, id := strings.TrimSpace(q.OwnerID), strings.TrimSpace(q.SubEventID), strings.TrimSpace(q.AssetID)
	if actor == "" || owner == "" || sub == "" || id == "" {
		return nil, nil
	}
	records, err := store.Find[bson.M](ctx, c.DB.Collection("activityResources"), resourceScope(owner, sub))
	if err != nil {
		return nil, err
	}
	for _, record := range records {
		if !assignmentManager(record, id, actor) {
			continue
		}
		before := resourceMap(record, "assetAssignmentIds")
		filterResourceAssets(record, func(key string) bool { return key != id })
		ids := ReferencedAssetIDs(record)
		cards, err := c.Details(ctx, c.DB, actor, ids)
		if err != nil {
			return nil, err
		}
		assets, excluded, err := resourceDetails(ctx, c.DB, ids)
		if err != nil {
			return nil, err
		}
		now := util.ISO(time.Now())
		group, err := writeResourceSnapshot(ctx, c.DB, record, resourceMetrics(record, assets, excluded), actor, now, true, false)
		if err != nil {
			return nil, err
		}
		if err = notifyAssignmentRemovals(ctx, c.DB, c.Outbox, record, before, actor, now); err != nil {
			return nil, err
		}
		if err = c.DeleteRequests(ctx, field(record, "assetOwnerUserId"), []string{id}, owner, sub, actor, now); err != nil {
			return nil, err
		}
		totals, err := updateResourceCounters(ctx, c.DB, owner, sub)
		if err != nil {
			return nil, err
		}
		if err = refreshEventMembers(ctx, c.DB, owner, true); err != nil {
			return nil, err
		}
		if len(totals) == 0 {
			totals = group
		}
		record["resourceMetricsByType"] = totals
		result := mapper.ResourceState(record, cards)
		return &result, nil
	}
	return nil, nil
}

func RemoveAssetFromResourceAssignments(ctx context.Context, db *mongo.Database, id, actor, now string) error {
	if id == "" {
		return nil
	}
	refs := bson.A{bson.M{"supplyContributionEntriesByAssetId." + id: bson.M{"$exists": true}}}
	for _, kind := range resourceTypes {
		refs = append(refs, bson.M{"assetAssignmentIds." + kind: id}, bson.M{"assetSettingsByType." + kind + "." + id: bson.M{"$exists": true}})
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityResources"), bson.M{"status": bson.M{"$ne": "D"}, "$or": refs})
	if err != nil {
		return err
	}
	var scopes [][2]string
	for _, row := range rows {
		if !slices.Contains(ReferencedAssetIDs(row), id) {
			continue
		}
		filterResourceAssets(row, func(key string) bool { return key != id })
		assets, excluded, err := resourceDetails(ctx, db, ReferencedAssetIDs(row))
		if err != nil {
			return err
		}
		if _, err = writeResourceSnapshot(ctx, db, row, resourceMetrics(row, assets, excluded), actor, now, true, false); err != nil {
			return err
		}
		key := [2]string{field(row, "ownerId"), field(row, "subEventId")}
		if key[0] != "" && key[1] != "" && !slices.Contains(scopes, key) {
			scopes = append(scopes, key)
		}
	}
	return RefreshResourceProjections(ctx, db, scopes)
}

// Transfer only the assignment whose current manager matches the departure.
func TransferScopedAssetManager(ctx context.Context, db *mongo.Database, event, sub, id, from, to string) (bool, error) {
	if from == "" || to == "" || from == to || id == "" || strings.ContainsAny(id, ".\x00") || strings.HasPrefix(id, "$") {
		return false, nil
	}
	for _, kind := range resourceTypes {
		path := "assetSettingsByType." + kind + "." + id + ".addedByUserId"
		filter := resourceScope(event, sub)
		filter[path] = from
		result, err := db.Collection("activityResources").UpdateOne(ctx, filter, bson.M{"$set": bson.M{path: to, "updatedDate": util.ISO(time.Now()), "updatedUser": to}})
		if err != nil {
			return false, err
		}
		if result.ModifiedCount == 1 {
			return true, refreshEventMembers(ctx, db, event, true)
		}
	}
	return false, nil
}
