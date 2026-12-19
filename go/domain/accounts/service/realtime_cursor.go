package service

import (
	"fmt"
	"maps"
	"math"
	"slices"
	"strconv"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	base "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
)

func decimal(v any) float64 {
	switch n := v.(type) {
	case float64:
		return n
	case int32:
		return float64(n)
	case int64:
		return float64(n)
	}
	return 0
}

func paymentTotals(u bson.M) (bson.M, string) {
	totals := bson.M{}
	// Objects.hash(outgoing, incoming, all) uses Map.hashCode and Double.hashCode.
	hash := uint32(1)
	for i, k := range []string{"paymentSpentTotals", "paymentIncomeTotals", "paymentAllTotals"} {
		values := doc(u[k])
		normalized := map[string]float64{}
		for _, key := range slices.Sorted(maps.Keys(values)) {
			currency := strings.ToUpper(strings.TrimSpace(key))
			if len(currency) == 3 && strings.Trim(currency, "ABCDEFGHIJKLMNOPQRSTUVWXYZ") == "" {
				normalized[currency] = math.Round(max(0, decimal(values[key]))*100) / 100
			}
		}
		var sum uint32
		for k, n := range normalized {
			bits := math.Float64bits(n)
			sum += uint32(util.JavaStringHash(k)) ^ uint32(bits) ^ uint32(bits>>32)
		}
		hash = 31*hash + sum
		totals[[]string{"outgoing", "incoming", "all"}[i]] = normalized
	}
	return totals, fmt.Sprintf("%x", hash)
}

func impressionsFingerprint(section bson.M) string {
	if section == nil {
		return ""
	}
	traits := []string{}
	for _, v := range list(section["personalityTraits"]) {
		if t := doc(v); t != nil {
			traits = append(traits, fmt.Sprintf("%s~%d~%d~%s", text(t, "id"), base.Count(t["percent"]), base.Count(t["evidenceCount"]), text(t, "lastRatedAtIso")))
		}
	}
	rating := strconv.FormatFloat(decimal(section["averageRating"]), 'f', -1, 64)
	if !strings.Contains(rating, ".") {
		rating += ".0"
	}
	n := func(k string) string { return strconv.Itoa(base.Count(section[k])) }
	labels := func(k string) string { return strings.Join(base.ProfileStrings(section[k]), ",") }
	src := strings.Join([]string{n("unreadCount"), rating, n("peopleMet"), n("totalEvents"), n("repeatCount"), n("noShowCount"), labels("vibeBadges"), labels("personalityBadges"), strings.Join(traits, ","), labels("categoryBadges")}, "|")
	return fmt.Sprintf("%x", uint32(util.JavaStringHash(src)))
}

// Existing clients retain several versions of the cursor across application upgrades.
func fingerprintOffset(size int) int {
	for _, offset := range []int{43, 42, 41, 40, 37, 36, 35, 29, 14} {
		if size >= offset+2 {
			return offset
		}
	}
	return 10
}

func realtimeCursor(u, menu bson.M, previous, payment string) string {
	id := text(u, "userId")
	escaped := strings.ReplaceAll(id, ":", "%3A")
	if strings.HasPrefix(previous, id+":") {
		previous = escaped + previous[len(id):]
	}
	parts := strings.Split(strings.TrimSpace(previous), ":")
	offset := fingerprintOffset(len(parts))
	stored := doc(u["impressions"])
	host, member := impressionsFingerprint(doc(stored["host"])), impressionsFingerprint(doc(stored["member"]))
	menu["impressionsHostChanged"] = len(parts) >= offset+2 && strings.TrimSpace(parts[offset]) != host
	menu["impressionsMemberChanged"] = len(parts) >= offset+2 && strings.TrimSpace(parts[offset+1]) != member
	cursor := []string{escaped}
	add := func(values bson.M, keys string) {
		for _, key := range strings.Fields(keys) {
			cursor = append(cursor, strconv.Itoa(base.Count(values[key])))
		}
	}
	add(menu, "game chats invitations events hosting cars accommodation supplies tickets contacts feedback")
	add(doc(menu["chat"]), "all event subEvent group service appSupport groupSupport contacts")
	add(doc(menu["event"]), "all active pending invitations hosting drafts trash")
	add(doc(menu["asset"]), "cars accommodation supplies tickets carsPending accommodationPending suppliesPending")
	add(doc(menu["feedbackCounts"]), "ownEvents pending feedbacked removed")
	add(menu, "adminJobs adminMetrics paymentRefundsPending notifications")
	cursor = append(cursor, payment, host, member)
	add(menu, "contactRequestsPending")
	cursor = append(cursor, "0")
	add(doc(menu["chat"]), "campaign cases")
	modules := doc(menu["menuCounters"])
	pairs := []string{}
	for _, k := range slices.Sorted(maps.Keys(modules)) {
		pairs = append(pairs, fmt.Sprintf("%s=%d", k, modules[k]))
	}
	summary := strings.ReplaceAll("{"+strings.Join(pairs, ", ")+"}", ":", "%3A")
	return strings.Join(append(cursor, summary, "0", "0"), ":")
}
