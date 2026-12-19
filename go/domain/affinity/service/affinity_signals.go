package service

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	distance "github.com/fssrepository/myscoutee-server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"math"
	"strings"
)

type affinityRule struct {
	key, label, strategy string
	weight               float64
}

var standardFields = []affinityRule{
	{"languages", "", "intersection", 2},
	{"physique", "", "exact", 3},
	{"profileDetails", "profile.details.interest", "intersection", 2},
	{"profileDetails", "profile.details.values", "intersection", 3},
	{"profileDetails", "profile.details.workout", "exact", 2},
	{"experience", "profile.experience.workplace", "intersection", 4},
	{"experience", "profile.experience.profession", "intersection", 3},
	{"experience", "profile.experience.school", "intersection", 4},
	{"experience", "profile.experience.education", "intersection", 2},
}
var standardImpressions = []affinityRule{
	{"member.personalityTraits", "", "trait-vector", 4},
	{"member.vibeBadges", "", "intersection", 2},
	{"member.categoryBadges", "", "intersection", 2},
}

type affinityConfig struct {
	rating                                  multipliers
	profile, impression                     []affinityRule
	distanceStrategy                        string
	distanceWeight, maxMeters, ownerContext float64
}

func affinityRules(config bson.M, key string, defaults []affinityRule) []affinityRule {
	if config == nil {
		return defaults
	}
	var rules []affinityRule
	for _, raw := range entries(config[key]) {
		r := object(raw)
		if name := field(r, "field"); name != "" {
			rules = append(rules, affinityRule{name, strings.ToLower(field(r, "labelKey")), strings.ToLower(field(r, "strategy")), number(r["multiplier"], 1)})
		}
	}
	return rules
}
func newAffinityConfig(config bson.M) affinityConfig {
	rule := object(config["distance"])
	limit := number(rule["maxMeters"], 0)
	if limit <= 0 {
		limit = 50_000
	}
	return affinityConfig{rating: multipliers(object(config["rating"])), profile: affinityRules(config, "profileRules", standardFields), impression: affinityRules(config, "impressionRules", standardImpressions),
		distanceStrategy: strings.ToLower(field(rule, "strategy")), distanceWeight: multipliers(config).get("distance", 5), maxMeters: limit, ownerContext: multipliers(config).get("ownerContext", 3)}
}

// Missing evidence contributes no weight. A measured zero still counts.
type signals struct{ sum, weight float64 }

func (s *signals) add(value, weight float64) {
	if math.IsNaN(value) || math.IsInf(value, 0) || weight <= 0 {
		return
	}
	s.sum += min(1, max(0, value)) * weight
	s.weight += weight
}
func (s signals) mean() float64 {
	if s.weight == 0 {
		return math.NaN()
	}
	return s.sum / s.weight
}
func harmonic(values ...float64) float64 {
	var total, count float64
	for _, v := range values {
		if math.IsNaN(v) {
			continue
		}
		if v <= 0 {
			return 0
		}
		total += 1 / min(1, v)
		count++
	}
	if count == 0 {
		return math.NaN()
	}
	return count / total
}
func affinitySection(u bson.M, key string) bson.M {
	role := "member"
	if strings.HasPrefix(key, "host.") {
		role = "host"
	}
	return object(object(u["impressions"])[role])
}
func affinityValues(u bson.M, experience bson.A, r affinityRule) map[string]bool {
	result := map[string]bool{}
	add := func(v string) {
		if s := strings.ToLower(strings.TrimSpace(v)); s != "" {
			result[s] = true
		}
	}
	addAll := func(v any) {
		for _, s := range accounts.ProfileStrings(v) {
			add(s)
		}
	}
	switch r.key {
	case "languages":
		addAll(u["languages"])
	case "physique", "gender", "horoscope", "city", "hostTier", "traitLabel":
		add(field(u, r.key))
	case "profileDetails":
		for _, group := range entries(u["profileDetails"]) {
			for _, raw := range entries(object(group)["rows"]) {
				row := object(raw)
				if r.label != "" && strings.ToLower(field(row, "labelKey")) == r.label {
					add(field(row, "value"))
					addAll(row["options"])
				}
			}
		}
	case "experience":
		for _, raw := range experience {
			entry := object(raw)
			kind := strings.ToLower(field(entry, "type"))
			switch {
			case kind == "workspace" && r.label == "profile.experience.workplace", kind == "school" && r.label == "profile.experience.school":
				add(field(entry, "org"))
			case kind == "workspace" && r.label == "profile.experience.profession", kind == "school" && r.label == "profile.experience.education":
				add(field(entry, "title"))
			}
		}
	case "member.vibeBadges", "member.personalityBadges", "member.categoryBadges", "host.vibeBadges", "host.personalityBadges", "host.categoryBadges":
		_, name, _ := strings.Cut(r.key, ".")
		addAll(affinitySection(u, r.key)[name])
	}
	return result
}
func overlap(a, b map[string]bool, exact bool) float64 {
	if len(a) == 0 || len(b) == 0 {
		return math.NaN()
	}
	n := 0
	for v := range a {
		if b[v] {
			if exact {
				return 1
			}
			n++
		}
	}
	return float64(n) / float64(len(a)+len(b)-n)
}
func traitVector(u bson.M, key string) map[string]float64 {
	v := map[string]float64{}
	for _, raw := range entries(affinitySection(u, key)["personalityTraits"]) {
		row := object(raw)
		id := strings.ToLower(util.FirstNonBlank(field(row, "id"), field(row, "label")))
		if id != "" && row["percent"] != nil {
			v[id] = min(1, max(0, number(row["percent"], 0)/100))
		}
	}
	return v
}
func traitCosine(a, b map[string]float64) float64 {
	dot, n1, n2 := 0., 0., 0.
	for k, x := range a {
		dot += x * b[k]
		n1 += x * x
	}
	for _, y := range b {
		n2 += y * y
	}
	if n1 == 0 || n2 == 0 {
		return math.NaN()
	}
	return dot / (math.Sqrt(n1) * math.Sqrt(n2))
}
func (c affinityConfig) compatibility(s *signals, a, b bson.M, x, y bson.A) {
	if a == nil || b == nil {
		return
	}
	for _, rule := range c.profile {
		if rule.strategy == "" || rule.strategy == "intersection" || rule.strategy == "exact" {
			s.add(overlap(affinityValues(a, x, rule), affinityValues(b, y, rule), rule.strategy == "exact"), rule.weight)
		}
	}
	if d, ok := distance.HaversineMeters(a, b); ok {
		ratio := min(1, d/c.maxMeters)
		value := 1 - ratio
		switch c.distanceStrategy {
		case "exponential":
			floor := math.Exp(-3)
			value = (math.Exp(-3*ratio) - floor) / (1 - floor)
		case "bucketed":
			value = 1 - math.Ceil(10*ratio)/10
		}
		s.add(value, c.distanceWeight)
	}
	for _, r := range c.impression {
		switch r.strategy {
		case "trait-vector":
			s.add(traitCosine(traitVector(a, r.key), traitVector(b, r.key)), r.weight)
		case "intersection":
			s.add(overlap(affinityValues(a, nil, r), affinityValues(b, nil, r), false), r.weight)
		}
	}
}

func sectionConfidence(section bson.M) float64 {
	var s, traits signals
	if avg := number(section["averageRating"], 0); avg > 0 {
		den := 5.
		if avg > 5 {
			den = 10
		}
		s.add(avg/den, 1)
	}
	for _, key := range []string{"peopleMet", "totalEvents", "repeatCount"} {
		if n := number(section[key], -1); n >= 0 {
			den := 20.
			if key == "repeatCount" {
				den = 10
			}
			s.add(n/den, 1)
		}
	}
	for _, raw := range entries(section["personalityTraits"]) {
		if n := number(object(raw)["evidenceCount"], -1); n >= 0 {
			traits.add(n/20, 1)
		}
	}
	s.add(traits.mean(), 1)
	return s.mean() * (1 - min(0.8, max(0, number(section["noShowCount"], 0))*0.2))
}
func userConfidence(user bson.M) float64 {
	var s signals
	for _, k := range []string{"member", "host"} {
		s.add(sectionConfidence(object(object(user["impressions"])[k])), 1)
	}
	return s.mean()
}
