package service

import (
	"cmp"
	"context"
	"errors"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	repo "github.com/fssrepository/myscoutee-server/go/domain/payments/repository"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
	"maps"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	price "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func text(d bson.M, key string) string { s, _ := d[key].(string); return strings.TrimSpace(s) }
func optional(value string) *string {
	if value == "" {
		return nil
	}
	return &value
}
func storedAmount(d bson.M, field string) *float64 {
	switch n := d[field].(type) {
	case float64:
		return &n
	case int32:
		return new(float64(n))
	case int64:
		return new(float64(n))
	}
	return nil
}

func basketItem(row bson.M) *dto.CheckoutBasketItem {
	id := text(row, "itemId")
	if id == "" {
		id = text(row, "_id")
		if key, ok := row["_id"].(bson.ObjectID); ok {
			id = key.Hex()
		}
	}
	label, source := text(row, "label"), text(row, "sourceId")
	if id == "" || source == "" || label == "" {
		return nil
	}
	state := checkoutResult(text(row, "resultState"))
	item := dto.CheckoutBasketItem{
		ID: id, Kind: cmp.Or(text(row, "kind"), "event"), SourceID: source, Label: label,
		SlotSourceID: text(row, "slotSourceId"), SlotTemplateID: text(row, "slotTemplateId"), SelectedDateKey: text(row, "selectedDateKey"),
		SubEventID: text(row, "subEventId"), ResourceType: text(row, "resourceType"), Detail: text(row, "detail"),
		Currency: cmp.Or(text(row, "currency"), "USD"), Quantity: max(1, accounts.Count(row["quantity"])),
		Status: text(row, "status"), ResultState: state, PricingSummaryRows: []dto.PricingSummaryRow{},
		CheckoutSessionID: text(row, "checkoutSessionId"), CreatedAtISO: text(row, "createdAtIso"), UpdatedAtISO: text(row, "updatedAtIso"), ExpiresAtISO: text(row, "expiresAtIso"),
	}
	if value := storedAmount(row, "amount"); value != nil {
		item.Amount = *value
	}
	rows, _ := row["pricingSummaryRows"].(bson.A)
	for _, raw := range rows {
		r, ok := raw.(bson.M)
		if !ok {
			continue
		}
		var detail *string
		if s, ok := r["detail"].(string); ok {
			detail = &s
		}
		item.PricingSummaryRows = append(item.PricingSummaryRows, dto.PricingSummaryRow{Key: text(r, "key"), Label: text(r, "label"), Detail: detail, Amount: storedAmount(r, "amount"), Currency: text(r, "currency"), Multiplier: int32(accounts.Count(r["multiplier"]))})
	}
	return &item
}

// The key includes the unmultiplied price. A label-only row must not become a zero charge.
func aggregatePricingRows(items []dto.CheckoutBasketItem) []dto.PricingSummaryRow {
	rows := []dto.PricingSummaryRow{}
	index := map[string]int{}
	for _, item := range items {
		for _, row := range item.PricingSummaryRows {
			if row.Label == "" {
				continue
			}
			detail := ""
			if row.Detail != nil {
				detail = strings.TrimSpace(*row.Detail)
			}
			unit := "none"
			if row.Amount != nil {
				unit = price.PriceNumber(*row.Amount)
			}
			currency := cmp.Or(row.Currency, item.Currency)
			key := cmp.Or(row.Key, row.Label) + "::" + detail + "::" + unit + "::" + currency
			i, found := index[key]
			if !found {
				i = len(rows)
				index[key] = i
				rows = append(rows, dto.PricingSummaryRow{Key: key, Label: row.Label, Detail: optional(detail), Currency: currency})
			}
			multiplier := max(1, row.Multiplier)
			rows[i].Multiplier += multiplier
			if row.Amount != nil {
				total := *row.Amount * float64(multiplier)
				if rows[i].Amount != nil {
					total += *rows[i].Amount
				}
				rows[i].Amount = new(price.RoundMoney(total))
			}
		}
	}
	return rows
}

func LoadBasket(ctx context.Context, db *mongo.Database, uid, source string) (*dto.CheckoutBasket, error) {
	uid, source = strings.TrimSpace(uid), strings.TrimSpace(source)
	if uid == "" || source == "" {
		return nil, nil
	}
	filter := repo.BasketFilter(source, repo.DisplayStates)
	filter["userId"] = uid
	rows, err := store.Find[bson.M](ctx, db.Collection(repo.BasketItems), filter, options.Find().SetSort(repo.BasketOrder))
	if err != nil {
		return nil, err
	}
	basket := &dto.CheckoutBasket{UserID: uid, SourceID: source, Status: "draft", AppliedPromoCodes: []string{}}
	for _, row := range rows {
		for _, code := range accounts.ProfileStrings(row["appliedPromoCodes"]) {
			basket.AppliedPromoCodes = append(basket.AppliedPromoCodes, strings.ToUpper(code))
		}
		item := basketItem(row)
		if item == nil {
			continue
		}
		if slices.Index(repo.BasketStatuses, item.Status) > slices.Index(repo.BasketStatuses, basket.Status) {
			basket.Status = item.Status
		}
		if basket.Currency == "" {
			basket.Currency = item.Currency
		}
		if basket.SlotSourceID == nil {
			basket.SlotSourceID = optional(item.SlotSourceID)
		}
		if basket.SelectedDateKey == nil {
			basket.SelectedDateKey = optional(item.SelectedDateKey)
		}
		if basket.CheckoutSessionID == nil {
			basket.CheckoutSessionID = optional(item.CheckoutSessionID)
		}
		if basket.ExpiresAtISO == nil {
			basket.ExpiresAtISO = optional(item.ExpiresAtISO)
		}
		line := checkoutLine(item)
		basket.LineItems = append(basket.LineItems, line)
		basket.TotalAmount += line.Amount
		basket.Items = append(basket.Items, *item)
	}
	if len(basket.Items) == 0 {
		return nil, nil
	}
	basket.PricingSummaryRows = aggregatePricingRows(basket.Items)
	basket.TotalAmount = price.RoundMoney(basket.TotalAmount)
	basket.AppliedPromoCodes = util.DistinctIDs(basket.AppliedPromoCodes)
	return basket, nil
}

const basketPurge = "event-checkout-basket-purge"

func checkoutStatus(s string) string {
	switch v := strings.TrimSpace(s); v {
	case "confirmed", "waiting", "approval-pending", "approved", "pay", "cancelled", "rejected":
		return v
	}
	return "draft"
}
func checkoutResult(s string) string {
	switch v := strings.TrimSpace(s); v {
	case "deleted", "succeeded", "failed":
		return v
	}
	return "pending"
}

func changeTracked(ctx context.Context, db *mongo.Database, group *string, filter, fields bson.M, track bool) (int, error) {
	c := db.Collection(repo.BasketItems)
	counted := maps.Clone(filter)
	if track {
		counted["expiresAtIso"] = bson.M{"$exists": true, "$nin": bson.A{"", nil}}
		counted["pendingCounterTracked"] = bson.M{"$ne": true}
	} else {
		counted["pendingCounterTracked"] = true
	}
	flags := maps.Clone(fields)
	flags["pendingCounterTracked"] = track
	result, err := c.UpdateMany(ctx, counted, bson.M{"$set": flags})
	if err != nil {
		return 0, err
	}
	delta := int(result.ModifiedCount)
	if !track {
		delta = -delta
	}
	if err = jobs.AdjustPendingCount(ctx, db, group, basketPurge, delta, "admin.jobs.table.affected"); err != nil {
		return 0, err
	}
	remaining, err := c.UpdateMany(ctx, filter, bson.M{"$set": fields})
	if err != nil {
		return 0, err
	}
	return int(result.ModifiedCount + remaining.ModifiedCount), nil
}

func UpdateBasketState(ctx context.Context, db *mongo.Database, user bson.M, req dto.CheckoutStateChange) (*dto.CheckoutBasket, error) {
	uid, source := text(user, "userId"), strings.TrimSpace(req.SourceID)
	if uid == "" || source == "" {
		return nil, nil
	}
	group, err := platform.JobGroup(ctx, db, user)
	if err != nil {
		return nil, err
	}
	state, result := checkoutStatus(req.CheckoutState), checkoutResult(req.ResultState)
	active := slices.Contains(repo.BasketStatuses, state) && slices.Contains(repo.ReservationStates, result)
	fields := bson.M{"status": state, "resultState": result, "reservationActive": active, "updatedAtIso": util.ISO(time.Now())}
	if session := strings.TrimSpace(req.CheckoutSessionID); session != "" {
		fields["checkoutSessionId"] = session
	}
	filter := repo.BasketFilter(source, repo.DisplayStates)
	filter["userId"] = uid
	if _, err = changeTracked(ctx, db, group, filter, fields, active && state != "pay"); err != nil {
		return nil, err
	}
	return LoadBasket(ctx, db, uid, source)
}

func SaveBasket(ctx context.Context, db *mongo.Database, user bson.M, req *dto.CheckoutRequest) (*dto.CheckoutBasket, int) {
	uid, source := text(user, "userId"), strings.TrimSpace(req.SourceID)
	if uid == "" {
		return nil, 401
	}
	if source == "" {
		return nil, 200
	}
	group, err := platform.JobGroup(ctx, db, user)
	if err != nil {
		return nil, 503
	}
	now := time.Now().UTC()
	at := util.ISO(now)
	state := checkoutStatus(req.CheckoutState)
	deadline := ""
	for _, item := range req.BasketItems {
		if item != nil && (item.Kind == "event" || item.Kind == "sub_event") {
			due, status := checkoutDeadline(ctx, db, user, req)
			if status != 200 {
				return nil, status
			}
			if state != "pay" && !due.After(time.Now()) {
				return nil, 409
			}
			deadline = util.ISO(due)
			break
		}
	}
	codes := make([]string, 0, len(req.AppliedPromoCodes))
	for _, code := range req.AppliedPromoCodes {
		codes = append(codes, strings.ToUpper(strings.TrimSpace(code)))
	}
	codes = util.DistinctIDs(codes)
	// Keep previous attempts for the payment audit. Only the current reservation holds a place.
	filter := repo.BasketFilter(source, repo.DisplayStates)
	filter["userId"] = uid
	if _, err := changeTracked(ctx, db, group, filter, bson.M{"resultState": "deleted", "reservationActive": false, "updatedAtIso": at}, false); err != nil {
		return nil, 503
	}
	for _, item := range req.BasketItems {
		if item == nil {
			continue
		}
		kind := strings.TrimSpace(item.Kind)
		id := cmp.Or(strings.TrimSpace(item.ID), kind+":"+source)
		status := checkoutStatus(cmp.Or(strings.TrimSpace(item.Status), state))
		result := checkoutResult(item.ResultState)
		active := slices.Contains(repo.BasketStatuses, status) && slices.Contains(repo.ReservationStates, result)
		expires := cmp.Or(deadline, strings.TrimSpace(item.ExpiresAtISO), util.ISO(now.Add(10*time.Minute)))
		track := active && status != "pay" && expires != ""
		pricing := item.PricingSummaryRows
		if pricing == nil {
			pricing = []dto.PricingSummaryRow{}
		}
		row := bson.M{
			"_id": bson.NewObjectID(), "itemId": id, "userId": uid, "sourceId": source, "kind": cmp.Or(kind, "event"),
			"slotSourceId": strings.TrimSpace(item.SlotSourceID), "slotTemplateId": strings.TrimSpace(item.SlotTemplateID),
			"selectedDateKey": strings.TrimSpace(item.SelectedDateKey), "subEventId": strings.TrimSpace(item.SubEventID),
			"resourceType": strings.TrimSpace(item.ResourceType), "label": strings.TrimSpace(item.Label), "detail": strings.TrimSpace(item.Detail),
			"amount": price.RoundMoney(item.Amount), "currency": cmp.Or(strings.TrimSpace(item.Currency), strings.TrimSpace(req.Currency), "USD"), "quantity": max(1, item.Quantity),
			"status": status, "resultState": result, "reservationActive": active, "pendingCounterTracked": track,
			"pricingSummaryRows": pricing, "appliedPromoCodes": codes, "checkoutSessionId": strings.TrimSpace(item.CheckoutSessionID),
			"updatedAtIso": at, "expiresAtIso": expires, "createdAtIso": cmp.Or(strings.TrimSpace(item.CreatedAtISO), at),
		}
		if _, err := db.Collection(repo.BasketItems).InsertOne(ctx, row); err != nil {
			if mongo.IsDuplicateKeyError(err) {
				return nil, 409
			}
			return nil, 503
		}
		if track && jobs.AdjustPendingCount(ctx, db, group, basketPurge, 1, "admin.jobs.table.affected") != nil {
			return nil, 503
		}
	}
	basket, err := LoadBasket(ctx, db, uid, source)
	if err != nil {
		return nil, 503
	}
	return basket, 200
}

// Approval unlocks checkout for a positive balance without a payment session.
// An expired draft must not be mistaken for an event with no checkout.
func ApprovalPayment(ctx context.Context, db *mongo.Database, uid, source, requested, now string) (basket *dto.CheckoutBasket, expired bool, err error) {
	basket, err = LoadBasket(ctx, db, uid, source)
	if err != nil {
		return nil, false, err
	}
	if basket == nil {
		err = db.Collection(repo.BasketItems).FindOne(ctx, bson.M{"userId": uid, "sourceId": source, "resultState": "deleted", "expiresAtIso": bson.M{"$gt": requested, "$lte": now}}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
		if err == mongo.ErrNoDocuments {
			return nil, false, nil
		}
		return nil, err == nil, err
	}
	if basket.ExpiresAtISO != nil {
		due := util.ParseExactInstant(*basket.ExpiresAtISO)
		if due == nil {
			return nil, false, errors.New("invalid checkout expiry")
		}
		expired = due.Before(time.Now())
	}
	return basket, expired, nil
}

func FinalizeReservation(ctx context.Context, db *mongo.Database, uid, source string, unpaid bool) error {
	return finalizeBasketReservation(ctx, db, uid, source, unpaid, false)
}
func finalizeBasketReservation(ctx context.Context, db *mongo.Database, uid, source string, unpaid, explicitPayment bool) error {
	user, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": uid}, options.FindOne().SetProjection(bson.M{"workspaceGroupId": 1})))
	if err != nil {
		return err
	}
	profile := bson.M{"userId": uid}
	if user != nil {
		profile["workspaceGroupId"] = (*user)["workspaceGroupId"]
	}
	if unpaid {
		_, err = UpdateBasketState(ctx, db, profile, dto.CheckoutStateChange{SourceID: source, CheckoutState: "approved", ResultState: "pending"})
		return err
	}
	group, err := platform.JobGroup(ctx, db, profile)
	if err != nil {
		return err
	}
	filter := bson.M{"userId": uid, "sourceId": source, "reservationActive": true}
	fields := bson.M{"status": "approved", "resultState": "succeeded", "reservationActive": false, "pendingCounterTracked": false, "updatedAtIso": util.ISO(time.Now())}
	_, err = changeTracked(ctx, db, group, filter, fields, false)
	if err != nil || explicitPayment {
		return err
	}
	return finalizePendingEventJoin(ctx, db, profile, source)
}

func ActiveReservations(ctx context.Context, db *mongo.Database, source string) (dto.CheckoutReservations, error) {
	counts := dto.CheckoutReservations{Slots: map[string]int{}, Optional: map[string]int{}}
	cursor, err := db.Collection(repo.BasketItems).Find(ctx, repo.BasketFilter(source, repo.ReservationStates),
		options.Find().SetSort(repo.BasketOrder).SetProjection(bson.M{"_id": 0, "kind": 1, "userId": 1, "itemId": 1, "slotSourceId": 1, "subEventId": 1, "quantity": 1}))
	if err != nil {
		return counts, err
	}
	defer cursor.Close(ctx)
	seen := map[[3]string]bool{}
	for cursor.Next(ctx) {
		var row bson.M
		if err := cursor.Decode(&row); err != nil {
			return counts, err
		}
		kind := text(row, "kind")
		key, target := text(row, "slotSourceId"), counts.Slots
		if kind == "sub_event" {
			key, target = text(row, "subEventId"), counts.Optional
		} else if kind != "event" {
			continue
		}
		item := text(row, "itemId")
		if item == "" {
			field := func(k string) string {
				s, ok := row[k].(string)
				if !ok {
					return "null"
				}
				return s
			}
			item = kind + ":" + field("slotSourceId") + ":" + field("subEventId")
		}
		id := [3]string{kind, text(row, "userId"), item}
		if seen[id] {
			continue
		}
		seen[id] = true
		if key != "" {
			target[key] += max(1, accounts.Count(row["quantity"]))
		}
	}
	return counts, cursor.Err()
}

func RetireCancelledReservations(ctx context.Context, db *mongo.Database, id string, participants []string) error {
	if len(participants) == 0 {
		return nil
	}
	group, err := platform.EventJobGroup(ctx, db, id)
	if err != nil {
		return err
	}
	scope := bson.M{"sourceId": id, "userId": bson.M{"$in": participants}, "status": bson.M{"$in": repo.BasketStatuses}, "resultState": bson.M{"$ne": "deleted"}}
	_, err = changeTracked(ctx, db, group, scope, bson.M{"resultState": "deleted", "reservationActive": false, "pendingCounterTracked": false, "updatedAtIso": util.ISO(time.Now())}, false)
	return err
}

// LoadCardStates reads only the visible page's basket rows. A failed slot
// wins over a pending slot, and deleted slots only count if none are left.
func LoadCardStates(ctx context.Context, db *mongo.Database, uid string, sources []string) (map[string]string, map[string]string, error) {
	states, reasons := map[string]string{}, map[string]string{}
	if uid == "" || len(sources) == 0 {
		return states, reasons, nil
	}
	q := repo.BasketFilter(bson.M{"$in": sources}, append(slices.Clone(repo.DisplayStates), "deleted"))
	q["userId"] = uid
	rows, err := store.Find[bson.M](ctx, db.Collection(repo.BasketItems), q, options.Find().SetProjection(bson.M{"_id": 0, "sourceId": 1, "resultState": 1, "status": 1}))
	if err != nil {
		return nil, nil, err
	}
	for _, row := range rows {
		id := text(row, "sourceId")
		if id == "" {
			continue
		}
		state := text(row, "resultState")
		old := states[id]
		switch state {
		case "deleted":
			if old == "" {
				states[id] = "deleted"
			}
			continue
		case "failed":
			states[id] = "failed"
		case "succeeded":
			if old == "" || old == "deleted" {
				states[id] = "succeeded"
			}
		default:
			if old != "failed" {
				states[id] = "pending"
			}
		}
		switch text(row, "status") {
		case "waiting":
			reasons[id] = "waitlist"
		case "approval-pending":
			if reasons[id] != "waitlist" {
				reasons[id] = "approval"
			}
		case "confirmed", "approved", "pay":
			if reasons[id] == "" {
				reasons[id] = "payment"
			}
		}
	}
	for id := range reasons {
		if states[id] == "succeeded" {
			delete(reasons, id)
		}
	}
	return states, reasons, nil
}
