package service

import (
	"context"
	"fmt"
	topics "github.com/fssrepository/myscoutee-server/go/common/util"
	"math"
	"strconv"
	"strings"
	"time"
	"unicode/utf16"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
)

type tokens map[string]bool

func hashText(v string) int {
	h := 0
	for _, c := range utf16.Encode([]rune(v)) {
		h = (h*31 + int(c)) % 104729
	}
	return h
}

func (t tokens) add(k, v string) {
	if s := topics.NormalizeTopic(v); s != "" {
		t[strings.TrimSpace(k)+":"+s] = true
	}
}

func (t tokens) words(k, v string) {
	for _, s := range strings.Fields(topics.NormalizeTopic(v)) {
		if util.Length(s) >= 3 {
			t.add(k, s)
		}
	}
}

func (t tokens) list(k string, v any) {
	switch items := v.(type) {
	case []string:
		for _, s := range items {
			t.add(k, s)
		}
	case bson.A:
		for _, item := range items {
			if s, ok := item.(string); ok {
				t.add(k, s)
			}
		}
	}
}

func (t tokens) score() float64 {
	total := 0
	for v := range t {
		total += hashText(v)%997 + 1
	}
	return float64(total)
}

func object(v any) bson.M             { d, _ := v.(bson.M); return d }
func entries(v any) bson.A            { items, _ := v.(bson.A); return items }
func field(d bson.M, k string) string { v, _ := d[k].(string); return strings.TrimSpace(v) }
func number(v any, fallback float64) float64 {
	switch n := v.(type) {
	case int:
		return float64(n)
	case int32:
		return float64(n)
	case int64:
		return float64(n)
	case float64:
		if !math.IsNaN(n) && !math.IsInf(n, 0) {
			return n
		}
	}
	return fallback
}

func userTokens(u bson.M) (tokens, tokens) {
	profile, details := tokens{}, tokens{}
	for key, label := range map[string]string{"city": "city", "physique": "physique", "horoscope": "horoscope", "gender": "gender", "hostTier": "host-tier", "traitLabel": "trait"} {
		profile.add("user:"+label, field(u, key))
	}
	profile.list("user:language", u["languages"])
	profile.words("user:headline", field(u, "headline"))
	profile.words("user:about", field(u, "about"))
	if id := topics.NormalizeTopic(field(u, "userId")); id != "" {
		profile[fmt.Sprintf("user:id-bucket:%d", hashText(id)%37)] = true
	}
	for _, group := range entries(u["profileDetails"]) {
		for _, item := range entries(object(group)["rows"]) {
			row := object(item)
			label := field(row, "labelKey")
			if label != "" {
				details.add(label, field(row, "value"))
				details.list(label+":option", row["options"])
			}
		}
	}
	return profile, details
}

func experienceTokens(rows bson.A) tokens {
	out := tokens{}
	for _, v := range rows {
		row := object(v)
		kind := strings.ToLower(field(row, "type"))
		a, b := kind, kind+".title"
		switch kind {
		case "workspace":
			a, b = "workplace", "profession"
		case "school":
			a, b = "school", "education"
		}
		out.add("profile.experience."+a, field(row, "org"))
		out.add("profile.experience."+b, field(row, "title"))
		out.add("profile.experience.city", field(row, "city"))
		out.words("profile.experience.description", field(row, "description"))
	}
	return out
}

type multipliers bson.M

func (m multipliers) get(key string, fallback float64) float64 {
	return max(0, number(object(m[key])["multiplier"], fallback))
}

func (m multipliers) impressions(value bson.M) (tokens, float64) {
	out := tokens{}
	score := 0.0
	for _, role := range []string{"host", "member"} {
		section := object(value[role])
		prefix := "impression:" + role + ":"
		for _, kind := range []string{"vibe", "personality", "category"} {
			out.list(prefix+kind, section[kind+"Badges"])
		}
		score += math.Round(min(10, max(0, number(section["averageRating"], 0)))*100) * m.get("impressionAverageRating", 29)
		score += max(0, number(section["peopleMet"], 0)) * m.get("impressionPeopleMet", 43)
		score += max(0, number(section["totalEvents"], 0)) * m.get("impressionTotalEvents", 37)
		score += max(0, number(section["repeatCount"], 0)) * m.get("impressionRepeatCount", 53)
		for _, v := range entries(section["personalityTraits"]) {
			row := object(v)
			out.add(prefix+"trait", util.FirstNonBlank(field(row, "id"), field(row, "label")))
			score += max(0, number(row["percent"], 0))*m.get("impressionTraitPercent", 7) + max(0, number(row["evidenceCount"], 0))*m.get("impressionTraitEvidenceCount", 23)
		}
	}
	return out, score
}

func activeScoringConfig(ctx context.Context, db *mongo.Database, u, projection bson.M) (bson.M, error) {
	group, err := platform.JobGroup(ctx, db, u)
	if err != nil {
		return nil, err
	}
	key := "default"
	if group != nil {
		key = *group
	}
	return scoringConfigForKey(ctx, db, key, projection)
}

func scoringConfigForKey(ctx context.Context, db *mongo.Database, key string, projection bson.M) (bson.M, error) {
	cfg, err := store.One[bson.M](db.Collection("affinityConfigs").FindOne(ctx, bson.M{"active": true, "key": key}, options.FindOne().SetProjection(projection).SetSort(bson.M{"version": -1})))
	if err != nil || cfg == nil {
		return nil, err
	}
	return *cfg, nil
}

func AbsoluteUser(ctx context.Context, db *mongo.Database, u bson.M) (float64, error) {
	cfg, err := activeScoringConfig(ctx, db, u, bson.M{"absolute.user": 1})
	if err != nil {
		return 0, err
	}
	m := multipliers(object(object(cfg["absolute"])["user"]))
	experience, err := store.One[bson.M](db.Collection("userExperienceProfiles").FindOne(ctx, bson.M{"userId": u["userId"]}))
	if err != nil {
		return 0, err
	}
	var items bson.A
	if experience != nil {
		items = entries((*experience)["entries"])
	}
	return userAffinity(u, items, m), nil
}
func userAffinity(u bson.M, items bson.A, m multipliers) float64 {
	profile, details := userTokens(u)
	impressions, bonus := m.impressions(object(u["impressions"]))
	digits := strings.Map(func(c rune) rune {
		if c >= '0' && c <= '9' {
			return c
		}
		return -1
	}, field(u, "height"))
	height, e := strconv.ParseInt(digits, 10, 32)
	if e != nil {
		height = 170
	}
	score := profile.score()*m.get("profileTokens", 97) + details.score()*m.get("profileDetailTokens", 97) +
		experienceTokens(items).score()*m.get("experienceTokens", 97) + impressions.score()*m.get("impressionTokens", 97) +
		max(18, math.Floor(number(u["age"], 30)))*m.get("age", 17) + float64(max(40, min(250, height)))*m.get("height", 11) +
		max(0, number(u["completion"], 0))*m.get("completion", 13) + bonus
	return max(0, score)
}

func freshness(times ...string) float64 {
	for _, stamp := range times {
		if ts, err := time.Parse(time.RFC3339Nano, strings.TrimSpace(stamp)); err == nil {
			return max(0, 100-math.Floor(math.Abs(time.Since(ts).Hours())/24))
		}
	}
	return 0
}

func hostConfidence(owner bson.M) float64 {
	host := object(object(owner["impressions"])["host"])
	score := math.Round(min(10, max(0, number(host["averageRating"], 0))) * 100)
	for key, weight := range map[string]float64{"peopleMet": 10, "totalEvents": 15, "repeatCount": 20} {
		score += max(0, math.Floor(number(host[key], 0))) * weight
	}
	for _, item := range entries(host["personalityTraits"]) {
		score += max(0, math.Floor(number(object(item)["evidenceCount"], 0))) * 5
	}
	return score
}

func AssetScores(ctx context.Context, db *mongo.Database, asset, owner bson.M) (float64, float64, error) {
	if owner == nil || asset == nil {
		return 0, 0, nil
	}
	cfg, err := activeScoringConfig(ctx, db, owner, bson.M{"absolute.asset": 1, "boost.asset": 1})
	if err != nil {
		return 0, 0, err
	}
	a, b := scoreAsset(cfg, asset, owner)
	return a, b, nil
}
func scoreAsset(cfg, asset, owner bson.M) (float64, float64) {
	return scoreAssetOwner(cfg, asset, number(owner["affinity"], 0), hostConfidence(owner))
}
func scoreAssetOwner(cfg, asset bson.M, ownerScore, confidence float64) (float64, float64) {
	absolute := multipliers(object(object(cfg["absolute"])["asset"]))
	boost := multipliers(object(object(cfg["boost"])["asset"]))
	content := tokens{}
	for _, key := range []string{"type", "title", "subtitle", "category", "city", "visibility"} {
		content.add("asset:"+key, field(asset, key))
	}
	content.words("asset:details", field(asset, "details"))
	content.list("asset:route", asset["routes"])
	for _, v := range entries(asset["policies"]) {
		policy := object(v)
		if policy == nil {
			continue
		}
		content.add("asset:policy:title", field(policy, "title"))
		content.add("asset:policy:description", field(policy, "description"))
		value := "optional"
		if policy["required"] == true {
			value = "required"
		}
		content.add("asset:policy:required", value)
	}
	affinity := content.score()*absolute.get("contentTokens", 83) + ownerScore*absolute.get("ownerAffinity", 1)
	var accepted, active float64
	for _, v := range entries(asset["requests"]) {
		req := object(v)
		if req == nil {
			continue
		}
		switch topics.NormalizeTopic(field(req, "status")) {
		case "d", "deleted":
			continue
		case "accepted":
			accepted++
		}
		active++
	}
	available := max(0, math.Floor(number(asset["capacityTotal"], 0))-accepted)
	score := available*boost.get("capacityAvailable", 7) + max(0, math.Floor(number(asset["quantity"], 0)))*boost.get("quantity", 11) + active*boost.get("requestCount", 13) + freshness(field(asset, "updatedDate"), field(asset, "createdDate"))*boost.get("freshness", 3) + confidence*boost.get("ownerConfidence", 0.25)
	return max(0, affinity), max(0, score)
}

func EventScores(ctx context.Context, db *mongo.Database, event bson.M, ids []string) (float64, float64, error) {
	cfg, err := activeScoringConfig(ctx, db, event, bson.M{"absolute.event": 1, "absolute.user": 1, "boost.event": 1})
	if err != nil {
		return 0, 0, err
	}
	scores, err := scorePeople(ctx, db, cfg, ids, nil)
	if err != nil {
		return 0, 0, err
	}
	a, b := scoreEvent(cfg, event, util.DistinctIDs(ids), scores)
	return a, b, nil
}

type participantScore struct{ affinity, host, previous float64 }

func scorePeople(ctx context.Context, db *mongo.Database, cfg bson.M, ids []string, scope bson.M) (map[string]participantScore, error) {
	scores := make(map[string]participantScore, len(ids))
	user := multipliers(object(object(cfg["absolute"])["user"]))

	filter := bson.M{"userId": bson.M{"$in": ids}}
	if scope != nil {
		filter = bson.M{"workspaceGroupId": scope}
	}
	if len(ids) > 0 || scope != nil {
		people, err := store.Find[bson.M](ctx, db.Collection("users"), filter, options.Find().SetProjection(bson.M{"userId": 1, "affinity": 1, "city": 1, "physique": 1, "horoscope": 1, "gender": 1, "hostTier": 1, "traitLabel": 1, "languages": 1, "headline": 1, "about": 1, "profileDetails": 1, "age": 1, "height": 1, "completion": 1, "impressions": 1}))
		if err != nil {
			return nil, err
		}
		if scope != nil {
			for _, p := range people {
				if id := field(p, "userId"); id != "" {
					ids = append(ids, id)
				}
			}
		}
		if len(ids) == 0 {
			return scores, nil
		}
		profiles, err := store.Find[bson.M](ctx, db.Collection("userExperienceProfiles"), bson.M{"userId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1, "entries": 1}))
		if err != nil {
			return nil, err
		}
		experiences := map[string]bson.A{}
		for _, p := range profiles {
			experiences[field(p, "userId")] = entries(p["entries"])
		}

		for _, p := range people {
			id := field(p, "userId")
			if id != "" {
				scores[id] = participantScore{userAffinity(p, experiences[id], user), hostConfidence(p), number(p["affinity"], 0)}
			}
		}
	}
	return scores, nil
}

func scoreEvent(cfg, event bson.M, ids []string, scores map[string]participantScore) (float64, float64) {
	absolute := multipliers(object(object(cfg["absolute"])["event"]))
	boost := multipliers(object(object(cfg["boost"])["event"]))
	content := tokens{}
	for fieldName, label := range map[string]string{"title": "title", "subtitle": "subtitle", "visibility": "visibility", "blindMode": "blind-mode", "location": "location", "frequency": "frequency", "creatorCity": "creator-city", "creatorGender": "creator-gender"} {
		content.add("event:"+label, field(event, fieldName))
	}
	content.list("event:topic", event["topics"])
	for _, raw := range entries(event["subEvents"]) {
		sub := object(raw)
		content.add("event:sub:name", field(sub, "name"))
		content.add("event:sub:location", field(sub, "location"))
	}
	var affinitySum, affinityCount, hostSum, hostCount float64
	for _, id := range ids {
		p := scores[id]
		if v := p.affinity; v > 0 && !math.IsInf(v, 0) {
			affinitySum += v
			affinityCount++
		}
		if v := p.host; v > 0 && !math.IsInf(v, 0) {
			hostSum += v
			hostCount++
		}
	}
	affinity := content.score()*absolute.get("contentTokens", 89) + affinitySum/max(1, affinityCount)*absolute.get("participantAffinity", 1)
	accepted := max(0, math.Floor(number(event["acceptedMembers"], 0)))
	remaining := max(0, math.Floor(number(event["capacityTotal"], 0))-accepted)
	score := math.Round(min(10, max(0, number(event["rating"], 0)))*100)*boost.get("rating", 29) + accepted*boost.get("acceptedMembers", 19) +
		max(0, math.Floor(number(event["pendingMembers"], 0)))*boost.get("pendingMembers", 11) + remaining*boost.get("capacityAvailable", 7) +
		freshness(field(event, "startAtIso"), field(event, "updatedDate"), field(event, "createdDate"))*boost.get("freshness", 5) +
		hostSum/max(1, hostCount)*boost.get("hostConfidence", 0.25)
	return max(0, affinity), max(0, score)
}
