package service

import (
	"cmp"
	"context"
	"maps"
	"math"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/service/revenue"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

// Match BigDecimal.valueOf(double).setScale(digits, HALF_EVEN). Multiplying
// the binary float first can move a decimal tie to either side of the midpoint.
func revenueMinor(amount float64, digits int64) (int64, bool) {
	if math.IsNaN(amount) || amount < 0 || amount > float64(p.MaximumRevenueMinor) {
		return 0, false
	}
	if amount == 0 {
		return 0, true
	}
	whole, frac, _ := strings.Cut(strconv.FormatFloat(amount, 'f', -1, 64), ".")
	if int64(len(frac)) <= digits {
		frac += "00000"
	}
	n, err := strconv.ParseInt(whole+frac[:digits], 10, 64)
	if err != nil {
		return 0, false
	}
	if frac[digits] > '5' || frac[digits] == '5' && (n%2 == 1 || strings.Trim(frac[digits+1:], "0") != "") {
		n++
	}
	return n, n <= p.MaximumRevenueMinor
}

type revenuePoint struct {
	events, assets, eventAmount, assetAmount int64
	captured, refunded, count                int64
	users                                    map[string]bool
}

func (v *revenuePoint) addPayment(captured, refunded int64, user string) bool {
	if v.captured > p.MaximumRevenueMinor-captured || v.refunded > p.MaximumRevenueMinor-refunded || v.count >= p.MaximumRevenuePaymentCount {
		return false
	}
	v.captured += captured
	v.refunded += refunded
	v.count++
	if user != "" {
		if v.users == nil {
			v.users = map[string]bool{}
		}
		v.users[user] = true
	}
	return true
}
func (v *revenuePoint) dto() bson.M {
	net := v.captured - v.refunded
	return bson.M{"payableEvents": v.events, "payableAssets": v.assets, "projectedEventMinor": v.eventAmount, "projectedAssetMinor": v.assetAmount,
		"capturedPaymentMinor": v.captured, "refundedPaymentMinor": v.refunded, "netPaymentMinor": net, "commissionBasisMinor": net, "estimatedCommissionMinor": p.RevenueCommissionMinor(net), "paymentCount": v.count, "payingUsers": len(v.users)}
}

type revenueCategory struct {
	label            string
	count, projected int64
}
type currencySummary struct {
	revenuePoint
	buyers, borrowers map[string]bool
	categories        map[string]*revenueCategory
	timeline          map[string]*revenuePoint
}
type revenueSummary struct {
	events, assets map[string]bool
	currencies     map[string]*currencySummary
	start, end     string
}

func (a *revenueSummary) currency(code string) *currencySummary {
	if a.currencies[code] == nil {
		a.currencies[code] = &currencySummary{buyers: map[string]bool{}, borrowers: map[string]bool{}, categories: map[string]*revenueCategory{}, timeline: map[string]*revenuePoint{}}
	}
	return a.currencies[code]
}
func (a *revenueSummary) point(c *currencySummary, day string) *revenuePoint {
	if day < a.start || day > a.end {
		return nil
	}
	if c.timeline[day] == nil {
		c.timeline[day] = &revenuePoint{}
	}
	return c.timeline[day]
}
func revenueDate(raw string) string {
	t, e := time.Parse(time.RFC3339Nano, strings.TrimSpace(raw))
	if e != nil {
		return ""
	}
	return t.UTC().Format(time.DateOnly)
}

func paymentAmounts(row payments.Payment) (string, int64, int64, bool) {
	code := strings.ToUpper(strings.TrimSpace(row.Currency))
	digits, ok := p.ISO4217FractionDigits(code)
	if !ok {
		return "", 0, 0, false
	}
	captured, ok := revenueMinor(row.Amount, digits)
	if !ok || captured <= 0 {
		return "", 0, 0, false
	}
	if row.Status == "approved" {
		return code, captured, 0, row.Refund == 0
	}
	refunded, ok := revenueMinor(row.Refund, digits)
	return code, captured, refunded, ok && refunded > 0 && refunded <= captured && strings.ToUpper(strings.TrimSpace(row.RefundCurrency)) == code
}

// A refund revises the original payment day. Keep only the daily amounts,
// including a day with no valid currency rows if it had finalized candidates.
type dailyAmounts map[string]*revenuePoint

func dailyHistory(ctx context.Context, db *mongo.Database, before string) (map[string]dailyAmounts, error) {
	days := map[string]dailyAmounts{}
	err := payments.Candidates(ctx, db, true, func(row payments.Payment) {
		day := revenueDate(row.Date)
		if day == "" || day >= before {
			return
		}
		if days[day] == nil {
			days[day] = dailyAmounts{}
		}
		code, captured, refunded, ok := paymentAmounts(row)
		if !ok {
			return
		}
		if days[day][code] == nil {
			days[day][code] = &revenuePoint{}
		}
		days[day][code].addPayment(captured, refunded, "")
	})
	return days, err
}

func pricingNumber(v any) float64 {
	switch n := v.(type) {
	case float64:
		return n
	case int32:
		return float64(n)
	case int64:
		return float64(n)
	}
	return -1
}
func addUnit(units map[string]int64, d bson.M) {
	if d == nil || d["enabled"] == false {
		return
	}
	code := strings.ToUpper(mapper.Text(d, "currency"))
	digits, ok := p.ISO4217FractionDigits(code)
	if !ok {
		return
	}
	unit, ok := revenueMinor(pricingNumber(d["basePrice"]), digits)
	if !ok {
		return
	}
	if d["slotPricingEnabled"] == true {
		list, _ := d["slotOverrides"].(bson.A)
		for _, v := range list {
			slot, _ := v.(bson.M)
			if price, ok := revenueMinor(pricingNumber(slot["price"]), digits); ok {
				unit = max(unit, price)
			}
		}
	}
	if unit > 0 && units[code] <= math.MaxInt64-unit {
		units[code] += unit
	}
}
func assetCategory(d bson.M) string {
	label := cmp.Or(mapper.Text(d, "type"), mapper.Text(d, "category"), "Asset")
	switch strings.ToLower(label) {
	case "transport", "vehicle":
		return "Transport"
	case "accommodation", "lodging", "property":
		return "Accommodation"
	case "supplies", "supply", "equipment", "gear":
		return "Supplies"
	}
	return label
}
func (a *revenueSummary) addProduct(d bson.M, asset bool) {
	units := map[string]int64{}
	count := max(1, int64(pricingNumber(d["capacityTotal"])))
	if asset {
		id := mapper.Text(d, "assetId")
		if id == "" {
			return
		}
		a.assets[id] = true
		count = max(1, int64(pricingNumber(d["quantity"])))
	} else {
		id := mapper.Text(d, "sourceId")
		if id == "" {
			return
		}
		a.events[id] = true
	}
	addUnit(units, nested(d, "pricing"))
	if !asset {
		list, _ := d["subEvents"].(bson.A)
		for _, v := range list {
			if sub, ok := v.(bson.M); ok && sub["optional"] == true {
				addUnit(units, nested(sub, "pricing"))
			}
		}
	}
	if len(units) == 0 {
		return
	}
	day := revenueDate(cmp.Or(mapper.Text(d, "createdDate"), mapper.Text(d, "updatedDate")))
	for code, unit := range units {
		if unit > math.MaxInt64/count {
			continue
		}
		amount := unit * count
		c := a.currency(code)
		point := a.point(c, day)
		if !asset {
			if c.eventAmount > math.MaxInt64-amount {
				continue
			}
			c.events++
			c.eventAmount += amount
			if point != nil {
				point.events++
				point.eventAmount += amount
			}
			continue
		}
		if c.assetAmount > math.MaxInt64-amount {
			continue
		}
		c.assets++
		c.assetAmount += amount
		label := assetCategory(d)
		if c.categories[label] == nil {
			c.categories[label] = &revenueCategory{label: label}
		}
		cat := c.categories[label]
		cat.count++
		cat.projected += amount
		if point != nil {
			point.assets++
			point.assetAmount += amount
		}
		requests, _ := d["requests"].(bson.A)
		for _, v := range requests {
			req, _ := v.(bson.M)
			if id := mapper.Text(req, "userId"); id != "" && strings.EqualFold(mapper.Text(req, "status"), "accepted") && strings.EqualFold(mapper.Text(req, "requestKind"), "borrow") {
				c.borrowers[id] = true
			}
		}
	}
}

func (a *revenueSummary) products(ctx context.Context, db *mongo.Database, asset bool) error {
	collection, filter := "events", bson.M{"ticketing": true, "generated": bson.M{"$ne": true}}
	fields := bson.M{"_id": 0, "createdDate": 1, "updatedDate": 1, "pricing": 1}
	if asset {
		collection, filter = "assets", bson.M{}
		for _, k := range []string{"assetId", "type", "category", "quantity", "requests.userId", "requests.status", "requests.requestKind"} {
			fields[k] = 1
		}
	} else {
		fields["sourceId"], fields["capacityTotal"], fields["subEvents.optional"], fields["subEvents.pricing"] = 1, 1, 1, 1
	}
	cur, err := db.Collection(collection).Find(ctx, filter, options.Find().SetProjection(fields))
	if err != nil {
		return err
	}
	defer cur.Close(ctx)
	for cur.Next(ctx) {
		var row bson.M
		if err := cur.Decode(&row); err != nil {
			return err
		}
		a.addProduct(row, asset)
	}
	return cur.Err()
}

var categorySeparator = regexp.MustCompile("[^a-z0-9]+")

func (c *revenueCategory) dto() bson.M {
	key := cmp.Or(strings.Trim(categorySeparator.ReplaceAllString(strings.ToLower(c.label), "-"), "-"), "asset")
	icon, tone := "category", "slate"
	var label, translation any = nil, "operator.revenue.category." + key
	switch key {
	case "accommodation":
		icon, tone = "hotel", "gold"
	case "transport":
		icon, tone = "directions_car", "blue"
	case "supplies":
		icon, tone = "inventory_2", "green"
	default:
		label, translation = c.label, nil
	}
	return bson.M{"key": key, "labelKey": translation, "label": label, "icon": icon, "tone": tone, "payableAssets": c.count, "projectedMinor": c.projected}
}

func (c *currencySummary) dto(code string, now time.Time) bson.M {
	data := c.revenuePoint.dto()
	digits, _ := p.ISO4217FractionDigits(code)
	data["currencyCode"], data["fractionDigits"], data["eventBuyers"], data["assetBorrowers"] = code, digits, len(c.buyers), len(c.borrowers)
	categories := slices.SortedFunc(maps.Values(c.categories), func(a, b *revenueCategory) int {
		return cmp.Or(cmp.Compare(b.projected, a.projected), cmp.Compare(a.label, b.label))
	})
	list := make([]bson.M, 0, len(categories))
	for _, cat := range categories {
		list = append(list, cat.dto())
	}
	data["assetCategories"] = list
	timeline := make([]bson.M, 0, 14)
	for i := 13; i >= 0; i-- {
		day := now.AddDate(0, 0, -i).Format(time.DateOnly)
		point := cmp.Or(c.timeline[day], &revenuePoint{}).dto()
		point["dateKey"], point["label"] = day, day
		timeline = append(timeline, point)
	}
	data["timeline"] = timeline
	return data
}

func Revenue(ctx context.Context, db *mongo.Database) (bson.M, int) {
	now := time.Now().UTC()
	a := revenueSummary{events: map[string]bool{}, assets: map[string]bool{}, currencies: map[string]*currencySummary{}, start: now.AddDate(0, 0, -13).Format(time.DateOnly), end: now.Format(time.DateOnly)}
	if a.products(ctx, db, false) != nil || a.products(ctx, db, true) != nil {
		return nil, 503
	}
	err := payments.Candidates(ctx, db, false, func(row payments.Payment) {
		code, captured, refunded, ok := paymentAmounts(row)
		if !ok {
			return
		}
		user, source := strings.TrimSpace(row.User), strings.TrimSpace(row.Source)
		c := a.currency(code)
		if !c.addPayment(captured, refunded, user) {
			return
		}
		if point := a.point(c, revenueDate(row.Date)); point != nil {
			point.addPayment(captured, refunded, user)
		}
		if user != "" {
			if a.events[source] {
				c.buyers[user] = true
			}
			if a.assets[source] {
				c.borrowers[user] = true
			}
		}
	})
	if err != nil {
		return nil, 503
	}
	currencies := make([]bson.M, 0, len(a.currencies))
	for _, code := range slices.Sorted(maps.Keys(a.currencies)) {
		currencies = append(currencies, a.currencies[code].dto(code, now))
	}
	return bson.M{"generatedAtIso": util.ISO(now), "rulesetVersion": p.RevenueRulesetVersion, "commissionRateBasisPoints": p.RevenueCommissionBasisPoints, "currencies": currencies}, 200
}
