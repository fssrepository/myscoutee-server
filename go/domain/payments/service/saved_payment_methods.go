package service

import (
	"cmp"
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"hash/maphash"
	"os"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode/utf16"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
)

func CardsAvailable(ctx context.Context, db *mongo.Database, demo bool) (bool, error) {
	if demo && strings.EqualFold(os.Getenv("PAYMENT_SIMULATOR_ENABLED"), "true") {
		provider, _ := DemoProvider(ctx)
		return provider == "stripe" || provider == "barion", nil
	}
	provider, err := providerID(ctx, db)
	if err == mongo.ErrNoDocuments {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	if provider != "stripe" && provider != "barion" {
		return false, nil
	}
	providers, err := store.Find[bson.M](ctx, db.Collection("paymentProviders"), bson.M{"enabled": true}, options.Find().SetProjection(bson.M{"_id": 1}))
	if err != nil {
		return false, err
	}
	if len(providers) != 2 {
		return false, nil
	}
	for _, p := range providers {
		if p["_id"] != "stripe" && p["_id"] != "barion" {
			return false, nil
		}
	}
	return true, nil
}
func providerID(ctx context.Context, db *mongo.Database) (string, error) {
	var row struct {
		Payment struct {
			ProviderID string `bson:"providerId"`
		} `bson:"payment"`
	}
	err := db.Collection("deploymentConfigurations").FindOne(ctx, bson.M{"_id": "deployment-configuration"}, options.FindOne().SetProjection(bson.M{"payment.providerId": 1})).Decode(&row)
	return strings.ToLower(strings.TrimSpace(row.Payment.ProviderID)), err
}

const cards = "savedPaymentMethods"
const registrations = "paymentMethodRegistrations"

var artworkKeys = []string{"midnight", "emerald", "coral", "graphite", "orbit", "aurora"}
var cardLocks [256]sync.Mutex
var cardSeed = maphash.MakeSeed()

func cardLock(uid string) *sync.Mutex {
	return &cardLocks[maphash.String(cardSeed, uid)%uint64(len(cardLocks))]
}
func demoSimulator(demo bool) bool {
	return demo && strings.EqualFold(os.Getenv("PAYMENT_SIMULATOR_ENABLED"), "true")
}

func cardExpired(row bson.M, now time.Time) bool {
	return accounts.Count(row["expiryKey"]) < now.Year()*100+int(now.Month())
}
func savedCard(row bson.M) bson.M {
	if row == nil {
		return nil
	}
	result := bson.M{"id": paymentID(row), "artworkKey": optional(text(row, "artworkKey")), "artworkUrl": "/media/public?key=payment-cards/card-" + cmp.Or(text(row, "artworkKey"), "null") + ".webp"}
	for _, k := range []string{"provider", "brand", "last4", "expiryMonth", "expiryYear", "cardholderName", "status", "createdAtIso", "updatedAtIso"} {
		result[k] = row[k]
	}
	return result
}
func registrationDTO(row, card bson.M) bson.M {
	if row == nil {
		return nil
	}
	res := bson.M{"id": paymentID(row), "provider": row["provider"], "status": row["status"], "paymentUrl": nil, "expiresAtIso": row["expiresAtIso"], "replacesPaymentMethodId": row["replacesPaymentMethodId"], "paymentMethod": savedCard(card)}
	if row["status"] == "pending" {
		res["paymentUrl"] = optional(text(row, "gatewayPaymentUrl"))
	}
	return res
}
func userCard(ctx context.Context, db *mongo.Database, uid, id string, active bool) (bson.M, int) {
	if strings.TrimSpace(id) == "" {
		return nil, 400
	}
	row, err := store.One[bson.M](db.Collection(cards).FindOne(ctx, bson.M{"_id": store.MongoID(strings.TrimSpace(id)), "userId": uid}))
	if err != nil {
		return nil, 503
	}
	if row == nil {
		return nil, 404
	}
	if active && ((*row)["status"] != "active" || cardExpired(*row, time.Now().UTC())) {
		return nil, 409
	}
	return *row, 200
}
func DeleteCard(ctx context.Context, db *mongo.Database, uid, id string, demo bool) int {
	lock := cardLock(uid)
	lock.Lock()
	defer lock.Unlock()
	row, status := userCard(ctx, db, uid, id, false)
	if status != 200 {
		return status
	}
	if row["status"] != "active" && row["status"] != "expired" {
		return 409
	}
	if demoSimulator(demo) {
		simulatorRequest(ctx, "DELETE", []string{"payment-methods", text(row, "provider"), text(row, "providerPaymentMethodRef")}, nil, nil)
	}
	result, err := db.Collection(cards).UpdateOne(ctx, bson.M{"_id": store.MongoID(paymentID(row)), "userId": uid, "status": bson.M{"$in": bson.A{"active", "expired"}}}, bson.M{"$set": bson.M{"status": "deleted", "updatedAtIso": util.ISO(time.Now())}, "$inc": bson.M{"version": int64(1)}})
	if err != nil {
		return 503
	}
	if result.ModifiedCount != 1 {
		return 409
	}
	return 204
}
func registrationState(status string) string {
	switch value := strings.ToLower(strings.TrimSpace(status)); value {
	case "pending", "completed", "cancelled", "expired":
		return value
	default:
		return "failed"
	}
}
func registrationTTL() time.Duration {
	raw := strings.TrimSpace(os.Getenv("PAYMENT_REGISTRATION_TTL"))
	normalized := strings.ToLower(strings.TrimPrefix(strings.ToUpper(raw), "PT"))
	d, err := time.ParseDuration(normalized)
	if err != nil || d <= 0 {
		return 10 * time.Minute
	}
	return d
}
func writeRegistration(ctx context.Context, db *mongo.Database, row, card bson.M) (bson.M, int) {
	version := row["version"]
	row["updatedAtIso"] = util.ISO(time.Now())
	row["version"] = int64(accounts.Count(version)) + 1
	result, err := db.Collection(registrations).ReplaceOne(ctx, bson.M{"_id": row["_id"], "userId": row["userId"], "version": version}, row)
	if err != nil {
		return nil, 503
	}
	if result.ModifiedCount != 1 {
		return nil, 409
	}
	return registrationDTO(row, card), 200
}
func completeRegistration(ctx context.Context, db *mongo.Database, reg bson.M, g gatewayRegistration) (bson.M, int) {
	uid, id := text(reg, "userId"), paymentID(reg)
	c := db.Collection(cards)
	find := func() (*bson.M, error) {
		return store.One[bson.M](c.FindOne(ctx, bson.M{"registrationId": id, "userId": uid}))
	}
	if existing, err := find(); err != nil {
		return nil, 503
	} else if existing != nil {
		return *existing, 200
	}
	token := strings.TrimSpace(g.ProviderToken)
	if token == "" {
		return nil, 400
	}
	digits := strings.Map(func(c rune) rune {
		if c >= '0' && c <= '9' {
			return c
		}
		return -1
	}, g.Last4)
	if len(digits) != 4 || g.ExpiryYear < 2000 || g.ExpiryYear > 2200 || g.ExpiryMonth < 1 || g.ExpiryMonth > 12 {
		return nil, 502
	}
	replaces := text(reg, "replacesPaymentMethodId")
	artwork := ""
	if replaces != "" {
		original, status := userCard(ctx, db, uid, replaces, true)
		if status != 200 {
			return nil, status
		}
		artwork = text(original, "artworkKey")
	} else {
		active, err := store.Find[bson.M](ctx, c, bson.M{"userId": uid, "status": "active"}, options.Find().SetProjection(bson.M{"artworkKey": 1}).SetLimit(int64(len(artworkKeys))))
		if err != nil {
			return nil, 503
		}
		if len(active) >= len(artworkKeys) {
			return nil, 409
		}
		for _, key := range artworkKeys {
			if !slices.ContainsFunc(active, func(row bson.M) bool { return text(row, "artworkKey") == key }) {
				artwork = key
				break
			}
		}
		if artwork == "" {
			return nil, 409
		}
	}
	name := strings.Join(strings.Fields(g.CardholderName), " ")
	if units := utf16.Encode([]rune(name)); len(units) > 64 {
		name = string(utf16.Decode(units[:64]))
	}
	at := util.ISO(time.Now())
	row := bson.M{"_id": "pm_" + util.UUID(), "version": int64(0), "userId": uid, "provider": reg["provider"], "registrationId": id, "providerPaymentMethodRef": token,
		"brand": util.FirstNonBlank(g.Brand, "Card"), "last4": digits, "expiryMonth": int32(g.ExpiryMonth), "expiryYear": int32(g.ExpiryYear), "expiryKey": int32(g.ExpiryYear*100 + g.ExpiryMonth),
		"cardholderName": name, "artworkKey": artwork, "status": "active", "createdAtIso": at, "updatedAtIso": at}
	if replaces != "" {
		row["replacesPaymentMethodId"] = replaces
	}
	if _, err := c.InsertOne(ctx, row); err != nil {
		if mongo.IsDuplicateKeyError(err) {
			if existing, err := find(); err == nil && existing != nil {
				return *existing, 200
			}
		}
		return nil, 503
	}
	if replaces != "" {
		result, err := c.UpdateOne(ctx, bson.M{"_id": store.MongoID(replaces), "userId": uid, "status": "active"}, bson.M{"$set": bson.M{"status": "replaced", "replacedByPaymentMethodId": row["_id"], "updatedAtIso": at}, "$inc": bson.M{"version": int64(1)}})
		if err != nil {
			return nil, 503
		}
		if result.ModifiedCount != 1 {
			return nil, 409
		}
	}
	return row, 200
}

func refreshRegistration(ctx context.Context, db *mongo.Database, row bson.M) (bson.M, int) {
	if id := text(row, "completedPaymentMethodId"); id != "" {
		card, status := userCard(ctx, db, text(row, "userId"), id, false)
		if status != 200 && status != 404 {
			return nil, status
		}
		return registrationDTO(row, card), 200
	}
	if slices.Contains([]string{"failed", "expired", "cancelled"}, text(row, "status")) {
		return registrationDTO(row, nil), 200
	}
	deadline := util.ParseInstant(text(row, "expiresAtIso"))
	if deadline == nil {
		return nil, 503
	}
	expired := !deadline.After(time.Now())
	gateway, status := simulatorRegistration(ctx, text(row, "gatewayRegistrationId"), nil)
	if status != 200 {
		if !expired {
			return nil, status
		}
		row["status"] = "expired"
		delete(row, "gatewayPaymentUrl")
		return writeRegistration(ctx, db, row, nil)
	}
	row["status"] = registrationState(gateway.Status)
	if row["status"] != "pending" {
		delete(row, "gatewayPaymentUrl")
	}
	if row["status"] != "completed" {
		return writeRegistration(ctx, db, row, nil)
	}
	card, status := completeRegistration(ctx, db, row, gateway)
	if status != 200 {
		return nil, status
	}
	row["completedPaymentMethodId"] = paymentID(card)
	return writeRegistration(ctx, db, row, card)
}
func CardRegistration(ctx context.Context, db *mongo.Database, uid, id string, demo bool, callback *string) (bson.M, int) {
	id = strings.TrimSpace(id)
	if id == "" {
		return nil, 400
	}
	if callback != nil {
		if registrationState(*callback) == "pending" {
			return nil, 400
		}
		lookup, err := store.One[bson.M](db.Collection(registrations).FindOne(ctx, bson.M{"_id": id}, options.FindOne().SetProjection(bson.M{"userId": 1})))
		if err != nil {
			return nil, 503
		}
		if lookup == nil {
			return nil, 404
		}
		uid = text(*lookup, "userId")
	}
	lock := cardLock(uid)
	lock.Lock()
	defer lock.Unlock()
	row, err := store.One[bson.M](db.Collection(registrations).FindOne(ctx, bson.M{"_id": id, "userId": uid}))
	if err != nil {
		return nil, 503
	}
	if row == nil {
		return nil, 404
	}
	if !demo && (*row)["status"] == "pending" {
		return nil, 503
	}
	return refreshRegistration(ctx, db, *row)
}
func pendingRegistration(ctx context.Context, db *mongo.Database, uid string, demo bool) (bson.M, error) {
	filter := bson.M{"userId": uid, "status": "pending"}
	sort := bson.D{{Key: "createdAtIso", Value: -1}}
	if demoSimulator(demo) {
		rows, err := store.Find[bson.M](ctx, db.Collection(registrations), filter, options.Find().SetSort(sort))
		if err != nil {
			return nil, err
		}
		for _, row := range rows {
			// Listing cards remains available when the simulator cannot be reached.
			_, _ = refreshRegistration(ctx, db, row)
		}
	}
	pending, err := store.One[bson.M](db.Collection(registrations).FindOne(ctx, filter, options.FindOne().SetSort(sort)))
	if pending == nil {
		return nil, err
	}
	return *pending, nil
}
func BeginRegistration(ctx context.Context, db *mongo.Database, uid string, demo bool, provider, replaces string) (bson.M, *PaymentError) {
	if !demoSimulator(demo) {
		return nil, paymentFailure(503)
	}
	lock := cardLock(uid)
	lock.Lock()
	defer lock.Unlock()
	pending, err := pendingRegistration(ctx, db, uid, demo)
	if err != nil {
		return nil, paymentFailure(503)
	}
	if pending != nil {
		return nil, paymentFailure(409)
	}
	active, failure := resolvePaymentProvider(ctx, db, demo, provider)
	if failure != nil {
		if failure.Code != "" && failure.CurrentProvider == nil {
			return nil, paymentFailure(503)
		}
		return nil, failure
	}
	replaces = strings.TrimSpace(replaces)
	if replaces != "" {
		if _, status := userCard(ctx, db, uid, replaces, true); status != 200 {
			return nil, paymentFailure(status)
		}
	} else {
		n, err := db.Collection(cards).CountDocuments(ctx, bson.M{"userId": uid, "status": "active"}, options.Count().SetLimit(int64(len(artworkKeys))))
		if err != nil {
			return nil, paymentFailure(503)
		}
		if n >= int64(len(artworkKeys)) {
			return nil, paymentFailure(409)
		}
	}
	now := time.Now().UTC().Truncate(time.Millisecond)
	id := "pmreg_" + util.UUID()
	row := bson.M{"_id": id, "version": int64(0), "userId": uid, "provider": active, "status": "pending", "createdAtIso": util.ISO(now), "updatedAtIso": util.ISO(now), "expiresAtIso": util.ISO(now.Add(registrationTTL()))}
	if replaces != "" {
		row["replacesPaymentMethodId"] = replaces
	}
	if _, err := db.Collection(registrations).InsertOne(ctx, row); err != nil {
		return nil, paymentFailure(503)
	}
	gateway, status := simulatorRegistration(ctx, id, bson.M{"registration_id": id, "user_reference": uid, "provider": active, "expires_at": row["expiresAtIso"], "callback_url": os.Getenv("PAYMENT_SIMULATOR_REGISTRATION_CALLBACK_URL")})
	if status != 200 {
		row["status"] = "failed"
		_, _ = writeRegistration(ctx, db, row, nil)
		return nil, paymentFailure(status)
	}
	row["gatewayRegistrationId"] = gateway.ID
	row["gatewayPaymentUrl"] = strings.TrimSpace(gateway.URL)
	row["status"] = registrationState(gateway.Status)
	result, status := writeRegistration(ctx, db, row, nil)
	if status != 200 {
		return nil, paymentFailure(status)
	}
	return result, nil
}

func SavedCards(ctx context.Context, db *mongo.Database, uid string, demo bool, page, size int) (bson.M, int) {
	lock := cardLock(uid)
	lock.Lock()
	defer lock.Unlock()
	pending, err := pendingRegistration(ctx, db, uid, demo)
	if err != nil {
		return nil, 503
	}
	active, canAdd := "", false
	if demoSimulator(demo) {
		if cfg, status := gatewayConfiguration(ctx); status == 200 {
			id := strings.ToLower(strings.TrimSpace(cfg.Provider))
			if id == "none" || id == "stripe" || id == "barion" {
				active = id
				canAdd = cfg.Connected && id != "none"
			}
		}
	}
	rows, err := store.Find[bson.M](ctx, db.Collection(cards), bson.M{"userId": uid, "status": bson.M{"$in": bson.A{"active", "expired"}}}, options.Find().SetProjection(bson.M{"providerPaymentMethodRef": 0}))
	if err != nil {
		return nil, 503
	}
	now := time.Now().UTC()
	rank := func(row bson.M) int {
		if row["status"] == "expired" || cardExpired(row, now) {
			return 2
		}
		if active != "" && !strings.EqualFold(text(row, "provider"), active) {
			return 1
		}
		return 0
	}
	n := 0
	for _, row := range rows {
		if row["status"] == "active" {
			n++
		}
	}
	slices.SortStableFunc(rows, func(a, b bson.M) int {
		return cmp.Or(cmp.Compare(rank(a), rank(b)), strings.Compare(text(b, "createdAtIso"), text(a, "createdAtIso")), strings.Compare(paymentID(a), paymentID(b)))
	})
	page, size = max(0, page), max(1, min(len(artworkKeys), size))
	from := min(len(rows), min(page, len(rows))*size)
	to := min(len(rows), from+size)
	items := make([]bson.M, 0, to-from)
	for _, row := range rows[from:to] {
		items = append(items, savedCard(row))
	}
	var next *string
	if to < len(rows) {
		next = new(strconv.Itoa(page + 1))
	}
	return bson.M{"items": items, "total": len(rows), "nextCursor": next, "canAdd": n < len(artworkKeys) && canAdd && pending == nil, "pendingRegistration": registrationDTO(pending, nil), "currentProvider": optional(active)}, 200
}
