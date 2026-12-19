package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"math"
	"strings"
)

func rateParticipants(rates []bson.M) []string {
	ids := make([]string, 0, len(rates)*2)
	for _, r := range rates {
		ids = append(ids, field(r, "ownerUserId"), field(r, "relatedUserId"), field(r, "secondaryRelatedUserId"))
	}
	return util.DistinctIDs(ids)
}
func rawRates(ctx context.Context, db *mongo.Database, ids, keys []string) ([]bson.M, error) {
	if len(ids) == 0 {
		return nil, nil
	}
	in := bson.M{"$in": ids}
	// A pair vote may have an outside voter. Only the two subjects must be in the batch.
	cases := bson.A{bson.M{"mode": "single", "ownerUserId": in, "relatedUserId": in}, bson.M{"mode": "pair", "relatedUserId": in, "secondaryRelatedUserId": in}}
	if len(keys) > 0 {
		cases = append(cases, bson.M{"syncKey": bson.M{"$in": keys}})
	}
	return store.Find[bson.M](ctx, db.Collection("userRates"), bson.M{"aggregated": bson.M{"$ne": true}, "$or": cases})
}

type affinityInputs struct {
	users       map[string]bson.M
	experiences map[string]bson.A
	evidence    map[pairKey][]bson.M
}

func (in affinityInputs) compatibility(c affinityConfig, s *signals, a, b string) {
	c.compatibility(s, in.users[a], in.users[b], in.experiences[a], in.experiences[b])
}
func sameRate(a, b bson.M) bool {
	if a["_id"] != nil && a["_id"] == b["_id"] {
		return true
	}
	return field(a, "syncKey") != "" && strings.EqualFold(field(a, "syncKey"), field(b, "syncKey"))
}
func reciprocal(row bson.M, evidence []bson.M) float64 {
	var latest string
	var score float64
	for _, r := range evidence {
		if sameRate(row, r) || field(r, "ownerUserId") != field(row, "relatedUserId") || field(r, "relatedUserId") != field(row, "ownerUserId") || !strings.EqualFold(field(r, "campaignId"), field(row, "campaignId")) {
			continue
		}
		when := field(r, "updatedDate")
		if n := rateScore(r["scoreGiven"]); n > 0 && (score == 0 || when > latest) {
			score = n
			latest = when
		}
	}
	return score
}

func (in affinityInputs) ownerSignal(c affinityConfig, row bson.M, owner, other string) float64 {
	var compatibility, combined signals
	in.compatibility(c, &compatibility, owner, other)
	combined.add(compatibility.mean(), 1)
	best := math.NaN()
	for _, r := range in.evidence[ratingPair(bson.M{"ownerUserId": owner, "relatedUserId": other})] {
		if sameRate(row, r) {
			continue
		}
		n := number(r["affinityScore"], 0)
		if n <= 0 {
			a, b := rateScore(r["scoreGiven"])/10, rateScore(r["scoreReceived"])/10
			if a > 0 && b > 0 {
				n = harmonic(a, b)
			} else {
				n = max(a, b) / 2
			}
		}
		if n > 0 && (math.IsNaN(best) || n > best) {
			best = n
		}
	}
	combined.add(best, 1)
	return combined.mean()
}
func (in affinityInputs) calculate(row bson.M, c affinityConfig) {
	owner, a, b := field(row, "ownerUserId"), field(row, "relatedUserId"), field(row, "secondaryRelatedUserId")
	pair := field(row, "mode") == "pair"
	inside := field(row, "socialContext") == "separated-friends"
	g, r := rateScore(row["scoreGiven"]), rateScore(row["scoreReceived"])
	if !pair {
		if n := reciprocal(row, in.evidence[ratingPair(row)]); n > 0 {
			r = n
			row["scoreReceived"] = n
		}
	}
	mutual := !pair && g > 0 && r > 0
	row["mutuallyRated"] = mutual
	var values, confidence signals
	if g > 0 {
		switch {
		case pair && inside:
			values.add(g/10, c.rating.get("pairInsideNetwork", 5))
		case pair:
			values.add(g/10, c.rating.get("pairOutsideNetwork", 2))
		case mutual:
			values.add(harmonic(g/10, r/10), c.rating.get("singleMutual", 10))
		default:
			values.add(g/10, c.rating.get("singleOneSided", 2))
		}
	}
	if pair {
		in.compatibility(c, &values, a, b)
		if inside {
			values.add(harmonic(in.ownerSignal(c, row, owner, a), in.ownerSignal(c, row, owner, b)), c.ownerContext)
		}
		confidence.add(userConfidence(in.users[a]), 1)
		confidence.add(userConfidence(in.users[b]), 1)
		if inside {
			confidence.add(userConfidence(in.users[owner]), 1)
		}
	} else {
		in.compatibility(c, &values, owner, a)
		confidence.add(userConfidence(in.users[owner]), 1)
		confidence.add(userConfidence(in.users[a]), 1)
	}
	row["affinityScore"] = 0.
	if values.weight > 0 {
		row["affinityScore"] = values.mean()
	}
	row["evidenceConfidence"] = 1.
	if confidence.weight > 0 {
		row["evidenceConfidence"] = confidence.mean()
	}
}

// Keep the evidence for the pair projections so writes don't need a second scan.
func applyAffinity(ctx context.Context, db *mongo.Database, rates, evidence []bson.M) (map[string]bson.M, error) {
	if len(rates) == 0 {
		return nil, nil
	}
	ids := rateParticipants(rates)
	users, err := loadRateUsers(ctx, db, ids, false)
	if err != nil {
		return nil, err
	}
	experiences, err := store.Find[bson.M](ctx, db.Collection("userExperienceProfiles"), bson.M{"userId": bson.M{"$in": ids}})
	if err != nil {
		return nil, err
	}
	in := affinityInputs{users: users, experiences: map[string]bson.A{}, evidence: map[pairKey][]bson.M{}}
	for _, r := range experiences {
		in.experiences[field(r, "userId")] = entries(r["entries"])
	}
	for _, r := range append(evidence, rates...) {
		if field(r, "mode") == "single" {
			key := ratingPair(r)
			in.evidence[key] = append(in.evidence[key], r)
		}
	}
	spaces, err := platform.WorkspaceBaseIDs(ctx, db)
	if err != nil {
		return nil, err
	}
	configs := map[string]affinityConfig{}
	for _, row := range rates {
		owner := users[field(row, "ownerUserId")]
		key := cmp.Or(spaces[field(owner, "workspaceGroupId")], "default")
		if _, ok := configs[key]; !ok {
			raw, err := scoringConfigForKey(ctx, db, key, bson.M{"profileRules": 1, "rating": 1, "impressionRules": 1, "ownerContext": 1, "distance": 1})
			if err != nil {
				return nil, err
			}
			configs[key] = newAffinityConfig(raw)
		}
		in.calculate(row, configs[key])
	}
	return users, nil
}
