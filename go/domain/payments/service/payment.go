package service

import (
	"cmp"
	"context"
	"errors"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	repo "github.com/fssrepository/myscoutee-server/go/domain/payments/repository"
	"math"
	"os"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	price "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type PaymentError struct {
	Status          int     `json:"-"`
	Code            string  `json:"code"`
	Message         string  `json:"message"`
	CurrentProvider *string `json:"currentProvider"`
}

func paymentFailure(status int) *PaymentError { return &PaymentError{Status: status} }
func providerChanged(active string) *PaymentError {
	message := "Payment provider changed to Cash only. Start payment again."
	if active == "stripe" || active == "barion" {
		message = "Payment provider changed to " + strings.ToUpper(active[:1]) + active[1:] + ". Reconnect your card."
	} else {
		active = ""
	}
	return &PaymentError{Status: 400, Code: "PAYMENT_PROVIDER_CHANGED", Message: message, CurrentProvider: optional(active)}
}
func resolvePaymentProvider(ctx context.Context, db *mongo.Database, demo bool, requested string) (string, *PaymentError) {
	requested = strings.ToLower(strings.TrimSpace(requested))
	var active string
	if demo && strings.EqualFold(os.Getenv("PAYMENT_SIMULATOR_ENABLED"), "true") {
		p, status := demoProvider(ctx, true)
		if status != 200 {
			return "", paymentFailure(status)
		}
		active, _ = p.(string)
		if active == "" {
			return "", providerChanged("")
		}
	} else {
		id, err := providerID(ctx, db)
		if err != nil {
			return "", paymentFailure(503)
		}
		if id == "" {
			if requested != "" {
				return "", providerChanged("")
			}
			return "", paymentFailure(503)
		}
		if _, err := AvailableProviders(ctx, db); err != nil {
			return "", paymentFailure(503)
		}
		active = id
	}
	if active != "stripe" && active != "barion" {
		return "", paymentFailure(503)
	}
	if requested != "" && requested != active {
		return "", providerChanged(active)
	}
	return active, nil
}

func paymentRecipient(ctx context.Context, db *mongo.Database, source string) (string, error) {
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": source}, options.Find().SetProjection(bson.M{"organizerUserId": 1, "creatorUserId": 1, "ownerUserId": 1}))
	if err != nil {
		return "", err
	}
	for _, row := range rows {
		if id := cmp.Or(text(row, "organizerUserId"), text(row, "creatorUserId"), text(row, "ownerUserId")); id != "" {
			return id, nil
		}
	}
	for _, asset := range util.DistinctIDs([]string{source, source[strings.LastIndex(source, ":")+1:]}) {
		row, err := store.One[bson.M](db.Collection("assets").FindOne(ctx, bson.M{"assetId": asset}, options.FindOne().SetProjection(bson.M{"ownerUserId": 1})))
		if err != nil {
			return "", err
		}
		if row != nil && text(*row, "ownerUserId") != "" {
			return text(*row, "ownerUserId"), nil
		}
	}
	return "", nil
}

func paymentDocument(ctx context.Context, db *mongo.Database, req *dto.CheckoutRequest, provider string) (bson.M, error) {
	recipient, err := paymentRecipient(ctx, db, req.SourceID)
	if err != nil {
		return nil, err
	}
	doc := bson.M{"_id": bson.NewObjectID(), "version": int64(0), "userId": req.UserID, "sourceId": req.SourceID, "provider": provider,
		"amount": price.RoundMoney(req.TotalAmount), "currency": cmp.Or(strings.ToUpper(strings.TrimSpace(req.Currency)), "USD"),
		"optionalSubEventIds": req.OptionalSubEventIDs, "acceptedPolicyIds": req.AcceptedPolicyIDs, "basketItems": req.BasketItems, "pricingSummaryRows": req.PricingSummaryRows, "lineItems": req.LineItems, "appliedPromoCodes": req.AppliedPromoCodes,
		"auditKind": "payment", "revisionNumber": int32(0), "bookingStatus": "initiated", "refundStatus": "none", "processedGatewayEventIds": bson.A{}, "createdDate": util.ISO(time.Now())}
	for k, v := range map[string]string{"recipientUserId": recipient, "paymentMethodId": req.PaymentMethodID, "slotSourceId": req.SlotSourceID} {
		if s := strings.TrimSpace(v); s != "" {
			doc[k] = s
		}
	}
	return doc, nil
}

func savePaymentBasket(ctx context.Context, db *mongo.Database, user bson.M, req *dto.CheckoutRequest, state, session string) int {
	req.CheckoutState = state
	for _, item := range req.BasketItems {
		if item != nil {
			item.Status = state
			item.CheckoutSessionID = session
		}
	}
	_, status := SaveBasket(ctx, db, user, req)
	return status
}
func Checkout(ctx context.Context, db *mongo.Database, user bson.M, demo bool, input dto.CheckoutRequest, requested string) (*dto.CheckoutSession, *PaymentError) {
	req, status := RepriceCheckout(ctx, db, user, input)
	if status != 200 {
		return nil, paymentFailure(status)
	}
	provider, gateway, failure := configuredProvider(ctx, db, demo, requested)
	if failure != nil {
		return nil, failure
	}
	session := &dto.CheckoutSession{Amount: req.TotalAmount, Currency: cmp.Or(strings.ToUpper(strings.TrimSpace(req.Currency)), "USD")}
	if gateway {
		session.ID, session.Provider, session.Mode, session.Status = "pay_"+util.UUID(), provider, "gateway", "pending"
	} else {
		session.ID, session.Provider, session.Mode, session.Status = "dummy_"+util.UUID(), "dummy", "dummy", "approved"
	}
	payment, err := paymentDocument(ctx, db, req, provider)
	if err != nil {
		return nil, paymentFailure(503)
	}
	payment["checkoutSessionId"] = session.ID
	payment["status"] = session.Status
	if !gateway {
		payment["gatewaySessionId"] = session.ID
	}
	if status = savePayment(ctx, db, user, payment, false); status != 200 {
		return nil, paymentFailure(status)
	}
	if status = savePaymentBasket(ctx, db, user, req, "confirmed", session.ID); status != 200 {
		return nil, paymentFailure(status)
	}
	return session, nil
}

func configuredProvider(ctx context.Context, db *mongo.Database, demo bool, requested string) (string, bool, *PaymentError) {
	switch strings.ToLower(strings.TrimSpace(os.Getenv("PAYMENT_ENABLE_PAY"))) {
	case "true":
		active, err := resolvePaymentProvider(ctx, db, demo, requested)
		return active, true, err
	case "", "false":
		return cmp.Or(strings.ToLower(strings.TrimSpace(requested)), "stripe"), false, nil
	default:
		return "", false, paymentFailure(503)
	}
}
func paymentAmount(row bson.M, key string) float64 { return refundAmount(storedAmount(row, key)) }
func persistPayment(ctx context.Context, db *mongo.Database, payment bson.M, existing bool) int {
	payments := db.Collection("payments")
	id := paymentID(payment)
	if !existing {
		payment["version"] = int64(0)
	}
	if existing {
		prior := payment["version"]
		version := int64(accounts.Count(prior)) + 1
		payment["version"] = version
		if oid, err := bson.ObjectIDFromHex(id); err == nil {
			payment["_id"] = oid
		}
		result, err := payments.ReplaceOne(ctx, bson.M{"_id": payment["_id"], "version": prior}, payment)
		if err != nil {
			return 503
		}
		if result.MatchedCount != 1 {
			return 409
		}
	} else if _, err := payments.InsertOne(ctx, payment); err != nil {
		if mongo.IsDuplicateKeyError(err) {
			return 409
		}
		return 503
	}
	return 200
}
func savePayment(ctx context.Context, db *mongo.Database, user, payment bson.M, existing bool) int {
	currency, uid := text(payment, "currency"), text(payment, "userId")
	primary := payment["auditKind"] == "payment"
	status := text(payment, "status")
	previous := paymentAmount(payment, "accountedSpentAmount")
	total := 0.0
	settled := status == "approved" || status == "captured" || status == "partially_refunded" || status == "refunded"
	refunded := paymentAmount(payment, "refundedAmount")
	releasedRefund := status == "released" && (refunded > 0 || slices.ContainsFunc(accounts.ProfileStrings(payment["processedGatewayEventIds"]), func(s string) bool { return strings.HasPrefix(s, "operation:refund-request:") }))
	if primary && (settled || status == "authorized" || releasedRefund) {
		total = paymentAmount(payment, "amount")
		if payment["euro"] == nil && (status != "released" || refunded > 0) {
			if day := paymentTime(cmp.Or(text(payment, "capturedAtIso"), text(payment, "gatewayApprovedAtIso"), text(payment, "createdDate"))); day != nil {
				if snapshot := euroSnapshot(ctx, db, user, total, currency, *day); snapshot != nil {
					payment["euro"] = snapshot
				}
			}
		}
	}
	if euro, ok := payment["euro"].(bson.M); primary && ok && text(payment, "refundedAtIso") != "" {
		applyEuroRefund(euro, min(total, refunded))
	}
	payment["accountedSpentAmount"] = total
	owner := text(payment, "affiliateOwnerUserId")
	cash := strings.EqualFold(text(payment, "provider"), "cash")
	if primary && payment["affiliateAttributionResolved"] != true {
		owner = ""
		delete(payment, "affiliateOwnerUserId")
		if !cash {
			registration, err := store.One[bson.M](db.Collection("affiliateRegistrations").FindOne(ctx, bson.M{"_id": store.MongoID(uid)}, options.FindOne().SetProjection(bson.M{"referrerUserId": 1})))
			if err != nil {
				return 503
			}
			if registration != nil {
				owner = text(*registration, "referrerUserId")
			}
		}
		payment["affiliateAttributionResolved"] = true
		if owner != "" {
			payment["affiliateOwnerUserId"] = owner
		}
	}
	if primary {
		payment["affiliateRevenuePending"] = owner != ""
	}
	if code := persistPayment(ctx, db, payment, existing); code != 200 {
		return code
	}
	payments := db.Collection("payments")
	id := paymentID(payment)
	version := int64(accounts.Count(payment["version"]))
	if !currencyCode.MatchString(currency) {
		return 200
	}
	if primary && owner != "" {
		gross, refund, bookings := int64(0), int64(0), int64(0)
		if settled && !cash {
			gross = int64(math.Round(total * 100))
			if text(payment, "refundedAtIso") != "" {
				refund = min(gross, int64(math.Round(refunded*100)))
			}
			if gross > 0 && payment["fulfillmentKind"] == "event_join" {
				bookings = 1
			}
		}
		if err := repo.RecordContribution(ctx, db, owner, id, version, currency, gross, refund, bookings); err == nil {
			_, _ = payments.UpdateOne(ctx, bson.M{"_id": payment["_id"], "version": version}, bson.M{"$set": bson.M{"affiliateRevenuePending": false}})
		}
	}
	return projectPaymentDelta(ctx, db, uid, text(payment, "recipientUserId"), currency, total-previous)
}
func projectPaymentDelta(ctx context.Context, db *mongo.Database, uid, recipient, currency string, amount float64) int {
	if !currencyCode.MatchString(currency) {
		return 200
	}
	delta := price.RoundMoney(amount)
	if math.Abs(delta) < 0.005 {
		return 200
	}
	for field, id := range map[string]string{"paymentSpentTotals": uid, "paymentIncomeTotals": recipient} {
		if id == "" {
			continue
		}
		if _, err := db.Collection("users").UpdateOne(ctx, bson.M{"userId": id}, bson.M{"$inc": bson.M{field + "." + currency: delta, "paymentAllTotals." + currency: delta}}); err != nil {
			return 503
		}
	}
	return 200
}

func paymentBySession(ctx context.Context, db *mongo.Database, id string) (bson.M, error) {
	id = strings.TrimSpace(id)
	if id == "" {
		return nil, nil
	}
	for _, key := range []string{"gatewaySessionId", "gatewayAuthorizationId", "checkoutSessionId", "_id"} {
		var value any = id
		if key == "_id" {
			value = store.MongoID(id)
		}
		row, err := store.One[bson.M](db.Collection("payments").FindOne(ctx, bson.M{key: value}))
		if err != nil {
			return nil, err
		}
		if row != nil {
			return *row, nil
		}
	}
	return nil, nil
}

func paymentID(row bson.M) string {
	if id, ok := row["_id"].(bson.ObjectID); ok {
		return id.Hex()
	}
	return text(row, "_id")
}
func revisionRoot(anchor bson.M) string {
	return cmp.Or(text(anchor, "revisionRootSessionId"), text(anchor, "checkoutSessionId"), text(anchor, "gatewaySessionId"), paymentID(anchor))
}
func latestRevision(ctx context.Context, db *mongo.Database, anchor bson.M) (bson.M, error) {
	root := revisionRoot(anchor)
	if root == "" {
		return anchor, nil
	}
	filter := bson.M{"revisionRootSessionId": root, "userId": text(anchor, "userId"), "sourceId": text(anchor, "sourceId")}
	rows, err := store.Find[bson.M](ctx, db.Collection("payments"), filter, options.Find().SetSort(bson.D{{Key: "revisionNumber", Value: -1}, {Key: "createdDate", Value: -1}}))
	if err != nil {
		return nil, err
	}
	var best bson.M
	for _, row := range rows {
		if best == nil || newerRevision(row, best) {
			best = row
		}
	}
	if best == nil {
		return anchor, nil
	}
	return best, nil
}
func newerRevision(row, previous bson.M) bool {
	n, old := accounts.Count(row["revisionNumber"]), accounts.Count(previous["revisionNumber"])
	if n != old {
		return n > old
	}
	at, prior := paymentTime(text(row, "createdDate")), paymentTime(text(previous, "createdDate"))
	return at != nil && (prior == nil || at.UnixMilli() > prior.UnixMilli())
}
func auditEntries[T any](row bson.M, key string) ([]T, error) {
	values, _ := row[key].(bson.A)
	result := make([]T, 0, len(values))
	for _, value := range values {
		if value == nil {
			continue
		}
		raw, err := bson.Marshal(value)
		if err != nil {
			return nil, err
		}
		var entry T
		if err = bson.Unmarshal(raw, &entry); err != nil {
			return nil, err
		}
		result = append(result, entry)
	}
	return result, nil
}
func PaymentAudit(ctx context.Context, db *mongo.Database, uid, source, session string) (bson.M, error) {
	uid, source = strings.TrimSpace(uid), strings.TrimSpace(source)
	if uid == "" || source == "" {
		return nil, nil
	}
	anchor, err := paymentBySession(ctx, db, session)
	if err != nil || text(anchor, "userId") != uid || text(anchor, "sourceId") != source {
		return nil, err
	}
	row, err := latestRevision(ctx, db, anchor)
	if err != nil {
		return nil, err
	}
	var policy *shared.PricingCancellationPolicy
	if row["cancellationPolicy"] != nil {
		raw, err := bson.Marshal(row["cancellationPolicy"])
		if err != nil {
			return nil, err
		}
		policy = &shared.PricingCancellationPolicy{}
		if err = bson.Unmarshal(raw, policy); err != nil {
			return nil, err
		}
	}
	items, err := auditEntries[dto.CheckoutBasketItem](row, "basketItems")
	if err != nil {
		return nil, err
	}
	prices, err := auditEntries[dto.PricingSummaryRow](row, "pricingSummaryRows")
	if err != nil {
		return nil, err
	}
	lines, err := auditEntries[dto.CheckoutLineItem](row, "lineItems")
	if err != nil {
		return nil, err
	}
	total := 0.0
	if value := storedAmount(row, "amount"); value != nil {
		total = price.RoundMoney(*value)
	}
	result := bson.M{"id": paymentID(row), "auditKind": cmp.Or(text(row, "auditKind"), "payment"), "revisionNumber": accounts.Count(row["revisionNumber"]), "amount": total, "currency": strings.ToUpper(cmp.Or(text(row, "currency"), "USD")),
		"basketItems": items, "pricingSummaryRows": prices, "lineItems": lines, "createdAtIso": row["createdDate"], "cancellationPolicy": policy, "refundPreview": paymentRefundPreview(row, policy, time.Now().UTC(), true)}
	for _, key := range []string{"userId", "sourceId", "checkoutSessionId", "provider", "status", "bookingStatus", "adjustmentAmount", "bookingQuantity", "supersedesPaymentId", "joinedAtIso", "bookingStartAtIso", "bookingEndAtIso"} {
		result[key] = row[key]
	}
	return result, nil
}

func prepareAuthorization(ctx context.Context, db *mongo.Database, demo bool, provider string, req *dto.CheckoutRequest, id, reference string) (authorizationResult, int) {
	processor, status := resolveGateway(ctx, db, demo, provider, true)
	if status != 200 {
		return authorizationResult{}, status
	}
	if provider == "stripe" {
		return processor.stripePrepare(ctx, req, id, reference)
	}
	return processor.barionPrepare(ctx, req, id, reference)
}

func compatiblePayment(payment bson.M, req *dto.CheckoutRequest) bool {
	if payment == nil {
		return true
	}
	for key, expected := range map[string]string{"userId": req.UserID, "sourceId": req.SourceID, "currency": cmp.Or(strings.ToUpper(strings.TrimSpace(req.Currency)), "USD")} {
		if actual := text(payment, key); actual != "" && expected != "" && actual != expected {
			return false
		}
	}
	return paymentAmount(payment, "amount") == price.RoundMoney(req.TotalAmount)
}

func Pay(ctx context.Context, db *mongo.Database, user bson.M, demo bool, input dto.CheckoutRequest, id, requested string) (*dto.CheckoutSession, *PaymentError) {
	id = strings.TrimSpace(id)
	provider, enabled, failure := configuredProvider(ctx, db, demo, requested)
	if failure != nil {
		return nil, failure
	}
	payment, err := paymentBySession(ctx, db, id)
	if err != nil {
		return nil, paymentFailure(503)
	}
	req, status := RepriceCheckout(ctx, db, user, input)
	if status != 200 {
		return nil, paymentFailure(status)
	}
	if !compatiblePayment(payment, req) {
		return nil, paymentFailure(409)
	}
	existing := payment != nil
	row, err := paymentDocument(ctx, db, req, provider)
	if err != nil {
		return nil, paymentFailure(503)
	}
	if !existing {
		payment = row
	} else {
		for _, key := range []string{"paymentMethodId", "slotSourceId"} {
			delete(payment, key)
		}
		for k, v := range row {
			switch k {
			case "_id", "version", "processedGatewayEventIds":
				continue
			case "bookingStatus", "createdDate", "refundStatus", "recipientUserId", "revisionNumber", "auditKind":
				if payment[k] != nil && payment[k] != "" {
					continue
				}
			}
			payment[k] = v
		}
	}
	session := &dto.CheckoutSession{ID: id, Provider: "dummy", Mode: "dummy", Status: "approved", Amount: req.TotalAmount, Currency: text(payment, "currency")}
	if enabled {
		if id == "" {
			return nil, paymentFailure(400)
		}
		result, status := prepareAuthorization(ctx, db, demo, provider, req, id, "")
		if status != 200 {
			return nil, paymentFailure(status)
		}
		state := result.Status
		switch state {
		case "customer_action_required":
			state = "requires_action"
		case "authorized", "captured", "released", "expired", "failed":
		default:
			state = "pending"
		}
		session = &dto.CheckoutSession{ID: result.CheckoutID, Provider: result.Provider, Mode: "gateway", Status: state, Amount: result.Amount, Currency: result.Currency, PaymentURL: optional(result.ActionURL)}
	} else if session.ID == "" {
		session.ID = "dummy_" + util.UUID()
	}
	if text(payment, "checkoutSessionId") == "" && id != "" {
		payment["checkoutSessionId"] = id
	}
	payment["gatewaySessionId"] = session.ID
	payment["status"] = session.Status
	if status = savePayment(ctx, db, user, payment, existing); status != 200 {
		return nil, paymentFailure(status)
	}
	if status = savePaymentBasket(ctx, db, user, req, "pay", text(payment, "checkoutSessionId")); status != 200 {
		return nil, paymentFailure(status)
	}
	return session, nil
}

func reusableAuthorization(ctx context.Context, db *mongo.Database, req *dto.CheckoutRequest, provider, kind string) (bson.M, error) {
	filter := bson.M{"userId": req.UserID, "sourceId": req.SourceID, "fulfillmentKind": kind, "status": bson.M{"$in": bson.A{"authorization_pending", "customer_action_required", "authorized", "captured"}}, "fulfillmentStatus": bson.M{"$ne": "failed"}, "bookingStatus": bson.M{"$ne": "cancelled"}}
	if provider != "" {
		filter["provider"] = provider
	}
	cur, err := db.Collection("payments").Find(ctx, filter)
	if err != nil {
		return nil, err
	}
	defer cur.Close(ctx)
	var found bson.M
	var latest int64
	for cur.Next(ctx) {
		var item bson.M
		if err := cur.Decode(&item); err != nil {
			return nil, err
		}
		if kind := text(item, "auditKind"); kind != "" && kind != "payment" {
			continue
		}
		if text(item, "paymentMethodId") != strings.TrimSpace(req.PaymentMethodID) || text(item, "slotSourceId") != strings.TrimSpace(req.SlotSourceID) || !strings.EqualFold(cmp.Or(text(item, "currency"), "USD"), cmp.Or(strings.TrimSpace(req.Currency), "USD")) || paymentAmount(item, "amount") != price.RoundMoney(req.TotalAmount) {
			continue
		}
		var stamp int64
		if t := paymentTime(text(item, "createdDate")); t != nil {
			stamp = t.UnixMilli()
		}
		if found == nil || stamp > latest {
			found = item
			latest = stamp
		}
	}
	return found, cur.Err()
}

func authorizationSession(row bson.M) *dto.CheckoutSession {
	status := text(row, "status")
	if status == "customer_action_required" {
		status = "requires_action"
	}
	return &dto.CheckoutSession{ID: text(row, "checkoutSessionId"), Provider: text(row, "provider"), Mode: "gateway", Status: status, Amount: paymentAmount(row, "amount"), Currency: cmp.Or(text(row, "currency"), "USD"), PaymentURL: optional(text(row, "gatewayActionUrl"))}
}
func AuthorizeCheckout(ctx context.Context, db *mongo.Database, user bson.M, demo bool, input dto.CheckoutRequest, requested, started, kind string) (*dto.CheckoutSession, *PaymentError) {
	req, status := RepriceCheckout(ctx, db, user, input)
	if status != 200 {
		return nil, paymentFailure(status)
	}
	lock := cardLock(req.UserID)
	lock.Lock()
	defer lock.Unlock()
	reuse := func(row bson.M) (*dto.CheckoutSession, *PaymentError) {
		if status := savePaymentBasket(ctx, db, user, req, "pay", text(row, "checkoutSessionId")); status != 200 {
			return nil, paymentFailure(status)
		}
		return authorizationSession(row), nil
	}
	if started = strings.TrimSpace(started); started != "" {
		row, err := reusableAuthorization(ctx, db, req, "", kind)
		if err != nil {
			return nil, paymentFailure(503)
		}
		if row != nil && (text(row, "checkoutSessionId") == started || text(row, "gatewaySessionId") == started || paymentID(row) == started) {
			return reuse(row)
		}
	}
	provider, enabled, failure := configuredProvider(ctx, db, demo, requested)
	if failure != nil {
		return nil, failure
	}
	card, status := userCard(ctx, db, req.UserID, req.PaymentMethodID, true)
	if status != 200 {
		return nil, paymentFailure(status)
	}
	if enabled && !strings.EqualFold(provider, text(card, "provider")) {
		changed := providerChanged(provider)
		changed.Status = 409
		return nil, changed
	}
	if enabled {
		reusable, err := reusableAuthorization(ctx, db, req, provider, kind)
		if err != nil {
			return nil, paymentFailure(503)
		}
		if reusable != nil {
			return reuse(reusable)
		}
	}
	payment, err := paymentDocument(ctx, db, req, provider)
	if err != nil {
		return nil, paymentFailure(503)
	}
	payment["fulfillmentKind"] = kind
	if !enabled {
		id := "dummy_" + util.UUID()
		payment["checkoutSessionId"], payment["gatewaySessionId"] = id, id
		payment["status"], payment["fulfillmentStatus"] = "approved", "succeeded"
		if status = savePayment(ctx, db, user, payment, false); status != 200 {
			return nil, paymentFailure(status)
		}
		if status = savePaymentBasket(ctx, db, user, req, "pay", id); status != 200 {
			return nil, paymentFailure(status)
		}
		return &dto.CheckoutSession{ID: id, Provider: "dummy", Mode: "dummy", Status: "approved", Amount: req.TotalAmount, Currency: text(payment, "currency")}, nil
	}
	reference := text(card, "providerPaymentMethodRef")
	if reference == "" {
		return nil, paymentFailure(409)
	}
	id := "pay_" + util.UUID()
	payment["checkoutSessionId"] = id
	payment["status"], payment["fulfillmentStatus"] = "authorization_pending", "pending"
	if status = savePayment(ctx, db, user, payment, false); status != 200 {
		return nil, paymentFailure(status)
	}
	_, err = UpdateBasketState(ctx, db, user, dto.CheckoutStateChange{SourceID: req.SourceID, CheckoutState: "pay", ResultState: "pending", CheckoutSessionID: id})
	status = 503
	if err == nil {
		var result authorizationResult
		result, status = prepareAuthorization(ctx, db, demo, provider, req, id, reference)
		if status == 200 {
			transition, code := applyGatewayAuthorization(ctx, db, user, id, result, "")
			if code == 200 {
				return authorizationSession(transition.payment), nil
			}
			status = code
		}
	}
	payment["status"], payment["failedAtIso"] = "failed", util.ISO(time.Now())
	payment["fulfillmentStatus"], payment["lastGatewayError"] = "failed", "Payment provider failure."
	// A callback that already advanced this version wins over a late request failure.
	if code := savePayment(ctx, db, user, payment, true); code != 200 {
		return nil, paymentFailure(code)
	}
	return nil, paymentFailure(status)
}

type gatewayTransition struct {
	payment                    bson.M
	newlyAuthorized, duplicate bool
}

func gatewayPayment(ctx context.Context, db *mongo.Database, internal string, result authorizationResult) (bson.M, int) {
	for _, key := range []struct{ field, id string }{{"checkoutSessionId", internal}, {"_id", internal}, {"gatewayAuthorizationId", result.AuthorizationID}, {"gatewaySessionId", result.CheckoutID}} {
		if key.id == "" {
			continue
		}
		var value any = key.id
		if key.field == "_id" {
			value = store.MongoID(key.id)
		}
		row, err := store.One[bson.M](db.Collection("payments").FindOne(ctx, bson.M{key.field: value}))
		if err != nil {
			return nil, 503
		}
		if row != nil {
			return *row, 200
		}
	}
	return nil, 404
}
func allowedGatewayTransition(prior, next string) bool {
	if prior == next {
		return true
	}
	switch prior {
	case "captured", "released", "expired":
		return false
	case "authorized":
		return slices.Contains([]string{"captured", "released", "expired", "failed"}, next)
	case "customer_action_required":
		return slices.Contains([]string{"authorization_pending", "authorized", "captured", "expired", "failed"}, next)
	case "failed":
		return slices.Contains([]string{"authorization_pending", "customer_action_required", "authorized", "captured", "expired"}, next)
	default:
		return true
	}
}

func applyGatewayAuthorization(ctx context.Context, db *mongo.Database, user bson.M, internal string, result authorizationResult, eventID string) (gatewayTransition, int) {
	for range 3 {
		row, status := gatewayPayment(ctx, db, strings.TrimSpace(internal), result)
		if status != 200 {
			return gatewayTransition{}, status
		}
		expected := paymentAmount(row, "amount")
		exact := slices.Contains([]string{"payment_method_ready", "authorization_pending", "customer_action_required", "authorized"}, result.Status)
		if text(row, "provider") != result.Provider || !strings.EqualFold(cmp.Or(text(row, "currency"), "USD"), cmp.Or(result.Currency, "USD")) || result.Amount < 0 || result.Amount > expected || exact && result.Amount != expected {
			return gatewayTransition{}, 409
		}
		if id := text(row, "gatewayAuthorizationId"); id != "" && result.AuthorizationID != "" && id != result.AuthorizationID {
			return gatewayTransition{}, 409
		}
		prior := text(row, "status")
		same := result.AuthorizationID != "" && result.AuthorizationID == text(row, "gatewayAuthorizationId") || result.AuthorizationID == "" && result.CheckoutID != "" && result.CheckoutID == text(row, "gatewaySessionId")
		ids := accounts.ProfileStrings(row["processedGatewayEventIds"])
		if eventID != "" && slices.Contains(ids, eventID) || eventID == "" && same && (prior == result.Status || prior == "captured" && result.Status == "authorized") || !allowedGatewayTransition(prior, result.Status) {
			return gatewayTransition{payment: row, duplicate: true}, 200
		}
		if eventID != "" {
			ids = append(ids, eventID)
			row["processedGatewayEventIds"] = ids[max(0, len(ids)-100):]
		}
		if result.CheckoutID != "" {
			row["gatewaySessionId"] = result.CheckoutID
		}
		if result.AuthorizationID != "" {
			row["gatewayAuthorizationId"] = result.AuthorizationID
		}
		row["status"], row["gatewayStatus"] = result.Status, result.ProviderStatus
		for k, v := range map[string]string{"gatewayActionUrl": result.ActionURL, "authorizationExpiresAtIso": result.CaptureBeforeISO} {
			if v = strings.TrimSpace(v); v != "" {
				row[k] = v
			} else {
				delete(row, k)
			}
		}
		stamp := map[string]string{"authorized": "gatewayApprovedAtIso", "captured": "capturedAtIso", "released": "releasedAtIso", "expired": "failedAtIso", "failed": "failedAtIso"}[result.Status]
		if stamp != "" && text(row, stamp) == "" {
			row[stamp] = util.ISO(time.Now())
		}
		if user == nil {
			owner, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": text(row, "userId")}, options.FindOne().SetProjection(bson.M{"workspaceGroupId": 1})))
			if err != nil {
				return gatewayTransition{}, 503
			}
			if owner != nil {
				user = *owner
			}
		}
		if status = savePayment(ctx, db, user, row, true); status == 409 {
			continue
		}
		return gatewayTransition{payment: row, newlyAuthorized: result.Status == "authorized" && prior != "authorized"}, status
	}
	return gatewayTransition{}, 409
}

func finalizePendingEventJoin(ctx context.Context, db *mongo.Database, user bson.M, source string) error {
	payment, err := latestOpenEventPayment(ctx, db, text(user, "userId"), source)
	if err != nil || payment == nil || text(payment, "bookingStatus") == "joined" {
		return err
	}
	payment["bookingStatus"] = "joined"
	payment["joinedAtIso"] = util.ISO(time.Now())
	if text(payment, "refundStatus") == "" {
		payment["refundStatus"] = "none"
	}
	if savePayment(ctx, db, user, payment, true) != 200 {
		return errors.New("unable to finalize pending event booking")
	}
	return nil
}

func paymentProfile(ctx context.Context, db *mongo.Database, payment bson.M) (bson.M, error) {
	row, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": text(payment, "userId")}, options.FindOne().SetProjection(bson.M{"workspaceGroupId": 1})))
	if row == nil {
		return nil, err
	}
	return *row, err
}
