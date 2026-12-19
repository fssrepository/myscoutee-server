package service

import (
	"cmp"
	"context"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"math"
	"slices"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
)

func nonblank(s string) *string {
	if s == "" {
		return nil
	}
	return &s
}
func requestEnd(req bson.M) int64 {
	b, _ := req["booking"].(bson.M)
	start := util.SortableDate(cmp.Or(text(b, "startAtIso"), text(req, "requestedAtIso")))
	if start == 0 {
		return 0
	}
	end := util.SortableDate(text(b, "endAtIso"))
	if end <= start {
		return start + 86400000
	}
	return end
}

func requestMetrics(asset bson.M, now int64) dto.AssetRequestMetrics {
	var m dto.AssetRequestMetrics
	for _, req := range assetRequests(asset) {
		if requestEnd(req) < now {
			continue
		}
		switch {
		case text(req, "requestKind") == "manual":
			m.AssignedItems++
		case text(req, "status") == "accepted":
			m.BorrowedItems++
		case !deletedRequest(req):
			m.PendingItems++
		}
	}
	m.ActiveItems = m.AssignedItems + m.BorrowedItems
	m.AllItems = m.ActiveItems + m.PendingItems
	return m
}

type assetAudience struct {
	users                  map[string]bson.M
	managers, participants map[[2]string]bool
	activeManager          map[string]bool
}

func loadAssetAudience(ctx context.Context, db *mongo.Database, assets []bson.M, viewer string) (*assetAudience, error) {
	a := &assetAudience{managers: map[[2]string]bool{}, participants: map[[2]string]bool{}, activeManager: map[string]bool{}}
	byID := map[string]bson.M{}
	ids := []string{}
	users := []string{viewer}
	for _, asset := range assets {
		id := text(asset, "assetId")
		if id == "" {
			continue
		}
		ids = append(ids, id)
		byID[id] = asset
		users = append(users, text(asset, "ownerUserId"))
		for _, req := range assetRequests(asset) {
			if text(req, "status") == "accepted" {
				uid := text(req, "userId")
				a.participants[[2]string{id, uid}] = true
				users = append(users, uid)
			}
		}
	}
	if len(ids) == 0 {
		return a, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "asset", "ownerId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"ownerId": 1, "userId": 1, "status": 1, "role": 1}))
	if err != nil {
		return nil, err
	}
	for _, row := range rows {
		id, uid := text(row, "ownerId"), text(row, "userId")
		if uid == "" {
			continue
		}
		if state := text(row, "status"); state != "deleted" && state != "pending" {
			a.participants[[2]string{id, uid}] = true
		}
		if text(row, "status") == "accepted" && (text(row, "role") == "Manager" || text(row, "role") == "Admin") {
			if uid == text(byID[id], "ownerUserId") && text(byID[id], "ownerReleasedAtIso") != "" {
				continue
			}
			a.managers[[2]string{id, uid}] = true
			users = append(users, uid)
		}
	}
	a.users, err = summarize(ctx, db, "users", "userId", users, bson.M{"userId": 1, "name": 1, "images": 1, "status": 1, "profileStatus": 1})
	if err != nil {
		return nil, err
	}
	for k := range a.managers {
		if k[1] != text(byID[k[0]], "ownerUserId") && assetUserActive(a.users[k[1]]) {
			a.activeManager[k[0]] = true
		}
	}
	return a, nil
}

func assetUserActive(user bson.M) bool {
	return user != nil && !slices.Contains([]string{"blocked", "deleted", "inactive"}, text(user, "profileStatus")) && !slices.Contains([]string{"B", "D", "I"}, strings.ToUpper(text(user, "status")))
}

func (a *assetAudience) menu(asset bson.M, viewer string) []string {
	result := []string{}
	if viewer == "" {
		return result
	}
	id, status := text(asset, "assetId"), text(asset, "status")
	same := text(asset, "ownerUserId") == viewer
	released := text(asset, "ownerReleasedAtIso") != ""
	if status == "T" {
		if same && !released {
			return []string{"restore"}
		}
		return result
	}
	k := [2]string{id, viewer}
	if status == "UR" && released && !same && assetUserActive(a.users[viewer]) && (a.managers[k] || !a.activeManager[id] && a.participants[k]) {
		result = append(result, "takeOver")
	}
	result = append(result, "share")
	if same && !released && !suppressedAsset(asset) {
		result = append(result, "edit", "delete")
	}
	return result
}

func bookingAmount(b bson.M, key string) *float64 {
	n := assetNumber(b, key)
	if n != nil {
		*n = max(0, *n)
	}
	return n
}
func assetNumber(b bson.M, key string) *float64 {
	var result float64
	switch v := b[key].(type) {
	case float64:
		result = v
	case int32:
		result = float64(v)
	case int64:
		result = float64(v)
	case int:
		result = float64(v)
	default:
		return nil
	}
	if math.IsNaN(result) || math.IsInf(result, 0) {
		return nil
	}
	return &result
}

func requestBooking(b bson.M) *shared.AssetRequestBooking {
	return requestBookingFields(b, true)
}

func requestBookingFields(b bson.M, includePrivate bool) *shared.AssetRequestBooking {
	if b == nil {
		return nil
	}
	str := func(k string) *string { return nonblank(text(b, k)) }
	result := &shared.AssetRequestBooking{
		EventID: str("eventId"), EventTitle: str("eventTitle"), SubEventID: str("subEventId"), SubEventTitle: str("subEventTitle"),
		SlotKey: str("slotKey"), SlotLabel: str("slotLabel"), Timeframe: str("timeframe"), StartAtISO: str("startAtIso"), EndAtISO: str("endAtIso"),
		TotalAmount: bookingAmount(b, "totalAmount"), PreviousTotalAmount: bookingAmount(b, "previousTotalAmount"), Currency: str("currency"),
		AcceptedPolicyIDs: []string{},
	}
	if includePrivate {
		result.AcceptedPolicyIDs = util.DistinctIDs(accounts.ProfileStrings(b["acceptedPolicyIds"]))
		result.PaymentSessionID = str("paymentSessionId")
	}
	if b["quantity"] != nil {
		n := accounts.Count(b["quantity"])
		result.Quantity = &n
	}
	if b["inventoryApplied"] == true {
		v := true
		result.InventoryApplied = &v
	}
	return result
}

func (a *assetAudience) canManage(asset bson.M, viewer string) bool {
	if !assetUserActive(a.users[viewer]) || text(asset, "status") == "T" {
		return false
	}
	if viewer == text(asset, "ownerUserId") {
		return text(asset, "ownerReleasedAtIso") == ""
	}
	return a.managers[[2]string{text(asset, "assetId"), viewer}]
}

func (a *assetAudience) requests(asset bson.M, viewer string) []shared.AssetMemberRequest {
	id, owner := text(asset, "assetId"), text(asset, "ownerUserId")
	manager := a.canManage(asset, viewer)
	result := []shared.AssetMemberRequest{}
	for _, v := range deduplicateRequests(assetRequests(asset)) {
		r := v.(bson.M)
		if deletedRequest(r) {
			continue
		}
		uid := text(r, "userId")
		status, gender := "pending", "man"
		if text(r, "status") == "accepted" {
			status = "accepted"
		}
		if text(r, "gender") == "woman" {
			gender = "woman"
		}
		actions := []string{}
		if manager && uid != "" && uid != owner && status == "accepted" && assetUserActive(a.users[uid]) && !a.managers[[2]string{id, uid}] {
			actions = append(actions, "makeManager")
		}
		b, _ := r["booking"].(bson.M)
		result = append(result, shared.AssetMemberRequest{ID: nonblank(requestID(r)), UserID: nonblank(uid), Name: text(r, "name"), Initials: text(r, "initials"), Gender: gender, Status: status, Note: text(r, "note"), RequestKind: requestKind(text(r, "requestKind")), RequestedAtISO: nonblank(text(r, "requestedAtIso")), Booking: requestBookingFields(b, viewer != "" && viewer == uid), MenuActions: actions})
	}
	return result
}

func (a *assetAudience) detail(asset bson.M, viewer string, now int64) (dto.AssetDetail, error) {
	kind, owner := text(asset, "type"), text(asset, "ownerUserId")
	d := dto.AssetDetail{ID: text(asset, "assetId"), Title: text(asset, "title"), Subtitle: text(asset, "subtitle"), Category: text(asset, "category"), City: text(asset, "city"), CapacityTotal: max(1, accounts.Count(asset["capacityTotal"])), Quantity: 1,
		Details: text(asset, "details"), ImageURL: text(asset, "imageUrl"), SourceLink: text(asset, "sourceLink"), Routes: util.DistinctIDs(accounts.ProfileStrings(asset["routes"])), PoliciesEnabled: asset["policiesEnabled"] == true, Policies: []shared.PolicyItem{},
		Visibility: "Public", Status: text(asset, "status"), OwnerUserID: nonblank(owner), Requests: a.requests(asset, viewer), Metrics: requestMetrics(asset, now), MenuActions: a.menu(asset, viewer), OwnerReleasedAtISO: text(asset, "ownerReleasedAtIso")}
	if ValidAssetType(kind) {
		d.Type = &kind
	}
	if asset["quantity"] != nil {
		d.Quantity = accounts.Count(asset["quantity"])
	} else if kind == "Supplies" {
		d.Quantity = d.CapacityTotal
	}
	if v := text(asset, "visibility"); v == "Friends only" || v == "Invitation only" {
		d.Visibility = v
	}
	if v, ok := asset["moderationStatus"].(string); ok {
		d.ModerationStatus = &v
	}
	if p := a.users[owner]; p != nil {
		name := text(p, "name")
		d.OwnerName = &name
		if images := accounts.ProfileStrings(p["images"]); len(images) > 0 {
			d.OwnerAvatarURL = nonblank(images[0])
		}
	}
	policies, _ := asset["policies"].(bson.A)
	for _, raw := range policies {
		policy, ok := raw.(bson.M)
		if !ok {
			continue
		}
		title, description, required := text(policy, "title"), text(policy, "description"), policy["required"] != false
		d.Policies = append(d.Policies, shared.PolicyItem{ID: nonblank(cmp.Or(text(policy, "id"), requestID(policy))), Title: &title, Description: &description, Required: &required})
	}
	if p, ok := asset["pricing"].(bson.M); ok {
		buf, err := bson.Marshal(p)
		if err != nil {
			return d, err
		}
		d.Pricing = &shared.PricingConfig{}
		if err = bson.Unmarshal(buf, d.Pricing); err != nil {
			return d, err
		}
	}
	return d, nil
}

func ReferencedAssetDetails(ctx context.Context, db *mongo.Database, viewer string, ids []string) ([]dto.AssetDetail, error) {
	if viewer == "" || len(ids) == 0 {
		return []dto.AssetDetail{}, nil
	}
	return queryAssetDetails(ctx, db, viewer, bson.M{"assetId": bson.M{"$in": util.DistinctIDs(ids)}}, true)
}

func AssignableAssetDetails(ctx context.Context, db *mongo.Database, subject bson.M, owner, sub string, ids []string) ([]dto.AssetDetail, error) {
	profile := text(subject, "userId")
	account := AssetAccount(subject)
	ids = util.DistinctIDs(ids)
	if account == "" || owner == "" || sub == "" || len(ids) == 0 {
		return []dto.AssetDetail{}, nil
	}
	// Bookings are held by the selected profile. Ownership and membership belong to its account.
	borrowed, err := store.Find[bson.M](ctx, db.Collection("assetRequests"), bson.M{
		"userId": profile, "assetId": bson.M{"$in": ids}, "requestKind": "borrow", "status": bson.M{"$in": bson.A{"pending", "accepted"}},
		"booking.eventId": owner, "booking.subEventId": sub,
	}, options.Find().SetProjection(bson.M{"assetId": 1}))
	if err != nil {
		return nil, err
	}
	members, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "asset", "ownerId": bson.M{"$in": ids}, "userId": account, "status": "accepted"}, options.Find().SetProjection(bson.M{"ownerId": 1}))
	if err != nil {
		return nil, err
	}
	eligible := make([]string, 0, len(borrowed)+len(members))
	for _, r := range borrowed {
		eligible = append(eligible, text(r, "assetId"))
	}
	for _, r := range members {
		eligible = append(eligible, text(r, "ownerId"))
	}
	query := bson.M{"assetId": bson.M{"$in": ids}, "$or": bson.A{bson.M{"ownerUserId": account}, bson.M{"assetId": bson.M{"$in": util.DistinctIDs(eligible)}}}}
	return queryAssetDetails(ctx, db, account, query, false)
}

func queryAssetDetails(ctx context.Context, db *mongo.Database, viewer string, query bson.M, includeUnderReview bool) ([]dto.AssetDetail, error) {
	result := []dto.AssetDetail{}
	rows, err := store.Find[bson.M](ctx, db.Collection("assets"), query)
	if err != nil {
		return nil, err
	}
	rows = slices.DeleteFunc(rows, func(row bson.M) bool {
		status := events.NormalizedStatus(strings.ToLower(text(row, "status")))
		return !includeUnderReview && status == "UR" || slices.Contains([]string{"B", "D", "I", "T"}, status)
	})
	audience, err := loadAssetAudience(ctx, db, rows, viewer)
	if err != nil {
		return nil, err
	}
	now := time.Now().UnixMilli()
	for _, row := range rows {
		d, err := audience.detail(row, viewer, now)
		if err != nil {
			return nil, err
		}
		result = append(result, d)
	}
	return result, nil
}

func assetModerated(row bson.M) bool {
	return text(row, "status") == "B" && slices.Contains([]string{"under-review", "rejected", "blocked"}, text(row, "moderationStatus"))
}

func suppressedAsset(row bson.M) bool {
	return slices.Contains([]string{"UR", "B", "D", "I", "T"}, events.NormalizedStatus(strings.ToLower(text(row, "status"))))
}

func borrowWindow(ctx context.Context, db *mongo.Database, event, sub string) (*dto.AssetBorrowWindow, error) {
	if event == "" || sub == "" {
		return nil, nil
	}
	root, _, found := strings.Cut(event, ":"+sub+":")
	if !found || root == "" {
		root = event
	}
	row, err := events.FindByIDOrSourceID(ctx, db, root)
	if err != nil || row == nil || text(*row, "status") != "A" {
		return nil, err
	}
	items, _ := (*row)["subEvents"].(bson.A)
	for _, raw := range items {
		item, _ := raw.(bson.M)
		start, end := text(item, "startAt"), text(item, "endAt")
		if text(item, "id") == sub && start != "" && end != "" {
			return &dto.AssetBorrowWindow{EventID: new(cmp.Or(text(*row, "sourceId"), event)), SubEventID: &sub, StartAtISO: &start, EndAtISO: &end}, nil
		}
	}
	return nil, nil
}

func visibleAsset(row bson.M, friends map[string]bool) bool {
	if status := text(row, "status"); status != "A" && status != "active" {
		return false
	}
	switch text(row, "visibility") {
	case "Invitation only":
		return false
	case "Friends only":
		return friends[text(row, "ownerUserId")]
	}
	return true
}

func AssetDetail(ctx context.Context, db *mongo.Database, user bson.M, id, event, sub string) (*dto.AssetDetail, error) {
	viewer := AssetAccount(user)
	if viewer == "" || id == "" {
		return nil, nil
	}
	var window *dto.AssetBorrowWindow
	if event != "" || sub != "" {
		if event == "" || sub == "" {
			return nil, nil
		}
		allowed, err := access.EventMemberAllowed(ctx, db, "asset.borrow.request", event, user)
		if err != nil || !allowed {
			return nil, err
		}
		window, err = borrowWindow(ctx, db, event, sub)
		if err != nil || window == nil {
			return nil, err
		}
	}
	match, err := store.One[bson.M](db.Collection("assets").FindOne(ctx, bson.M{"assetId": id}))
	if err != nil || match == nil {
		return nil, err
	}
	row := *match
	same := viewer == text(row, "ownerUserId")
	if suppressedAsset(row) && !(window == nil && same && assetModerated(row)) {
		return nil, nil
	}
	if !same {
		var friends map[string]bool
		if text(row, "visibility") == "Friends only" {
			friends, err = (accounts.FriendshipFacts{DB: db}).LoadFriendIDs(ctx, viewer)
			if err != nil {
				return nil, err
			}
		}
		if !visibleAsset(row, friends) {
			return nil, nil
		}
	}
	audience, err := loadAssetAudience(ctx, db, []bson.M{row}, viewer)
	if err != nil {
		return nil, err
	}
	result, err := audience.detail(row, viewer, time.Now().UnixMilli())
	result.BorrowWindow = window
	return &result, err
}

func AssetAccount(user bson.M) string {
	return cmp.Or(text(user, "accountUserId"), text(user, "userId"))
}

func assetPriceLabel(p *shared.PricingConfig) *string {
	if p == nil || p.Enabled == nil || !*p.Enabled {
		return nil
	}
	if p.BasePrice == nil || math.IsNaN(*p.BasePrice) || math.IsInf(*p.BasePrice, 0) || *p.BasePrice <= 0 {
		return new("Free borrow")
	}
	currency := "USD"
	if p.Currency != nil {
		currency = cmp.Or(strings.TrimSpace(*p.Currency), currency)
	}
	amount := *p.BasePrice
	if _, valid := payments.CurrencyDigits(currency); !valid {
		return new(currency + " " + strconv.FormatFloat(math.Round(amount), 'f', 0, 64))
	}
	// Java 25 NumberFormat with Locale.US and zero fractional digits.
	symbol := currency
	switch currency {
	case "AUD":
		symbol = "A$"
	case "BRL":
		symbol = "R$"
	case "CAD":
		symbol = "CA$"
	case "CNY":
		symbol = "CN¥"
	case "EUR":
		symbol = "€"
	case "GBP":
		symbol = "£"
	case "HKD":
		symbol = "HK$"
	case "ILS":
		symbol = "₪"
	case "INR":
		symbol = "₹"
	case "JPY":
		symbol = "¥"
	case "KRW":
		symbol = "₩"
	case "MXN":
		symbol = "MX$"
	case "NZD":
		symbol = "NZ$"
	case "PHP":
		symbol = "₱"
	case "TWD":
		symbol = "NT$"
	case "USD":
		symbol = "$"
	case "VND":
		symbol = "₫"
	case "XAF":
		symbol = "FCFA"
	case "XCD":
		symbol = "EC$"
	case "XCG":
		symbol = "Cg."
	case "XOF":
		symbol = "F CFA"
	case "XPF":
		symbol = "CFPF"
	case "XXX":
		symbol = "¤"
	}
	digits := strconv.FormatFloat(math.RoundToEven(amount), 'f', 0, 64)
	var b strings.Builder
	b.WriteString(symbol)
	for i, c := range digits {
		if i > 0 && (len(digits)-i)%3 == 0 {
			b.WriteByte(',')
		}
		b.WriteRune(c)
	}
	return new(b.String())
}

func assetCard(d dto.AssetDetail) dto.Asset {
	location := d.City
	if d.Type != nil && *d.Type == "Accommodation" && len(d.Routes) > 0 {
		location = d.Routes[0]
	}
	policies := 0
	if d.PoliciesEnabled {
		policies = len(d.Policies)
	}
	return dto.Asset{ID: d.ID, Type: d.Type, Title: d.Title, Subtitle: d.Subtitle, Category: d.Category, City: d.City,
		CapacityTotal: d.CapacityTotal, Quantity: d.Quantity, Description: d.Details, ImageURL: d.ImageURL, SourceLink: d.SourceLink, LocationLabel: location, PriceLabel: assetPriceLabel(d.Pricing),
		PoliciesEnabled: d.PoliciesEnabled, PolicyCount: policies, Visibility: d.Visibility, Status: d.Status, OwnerUserID: d.OwnerUserID, OwnerName: d.OwnerName, Requests: d.Requests, Metrics: d.Metrics, MenuActions: d.MenuActions, OwnerReleasedAtISO: d.OwnerReleasedAtISO, OwnerAvatarURL: d.OwnerAvatarURL, ModerationStatus: d.ModerationStatus}
}

func QueryAssets(ctx context.Context, db *mongo.Database, user bson.M) ([]dto.Asset, error) {
	viewer := AssetAccount(user)
	result := []dto.Asset{}
	if viewer == "" {
		return result, nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("assets"), bson.M{"$or": bson.A{bson.M{"ownerUserId": viewer}, bson.M{"status": "UR"}}}, options.Find().SetSort(bson.D{{Key: "updatedDate", Value: -1}}))
	if err != nil {
		return nil, err
	}
	audience, err := loadAssetAudience(ctx, db, rows, viewer)
	if err != nil {
		return nil, err
	}
	now := time.Now().UnixMilli()
	for _, row := range rows {
		if text(row, "assetId") == "" {
			continue
		}
		if text(row, "status") == "UR" {
			if !slices.Contains(audience.menu(row, viewer), "takeOver") {
				continue
			}
		} else if suppressedAsset(row) && !assetModerated(row) {
			continue
		}
		d, err := audience.detail(row, viewer, now)
		if err != nil {
			return nil, err
		}
		result = append(result, assetCard(d))
	}
	return result, nil
}

func ModerationDetail(ctx context.Context, db *mongo.Database, id string) (*dto.AssetDetail, error) {
	row, err := store.One[bson.M](db.Collection("assets").FindOne(ctx, bson.M{"assetId": id}))
	if row == nil || err != nil {
		return nil, err
	}
	d, err := (&assetAudience{}).detail(*row, text(*row, "ownerUserId"), time.Now().UnixMilli())
	return &d, err
}
