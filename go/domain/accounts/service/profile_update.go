package service

import (
	"context"
	"maps"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"

	base "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	notifications "github.com/fssrepository/myscoutee-server/go/domain/notifications/service"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
)

type ProfileWriter struct{}

func (ProfileWriter) JobGroup(ctx context.Context, db *mongo.Database, u bson.M) (*string, error) {
	return platform.JobGroup(ctx, db, u)
}

func (ProfileWriter) Enrich(ctx context.Context, db *mongo.Database, u, input, fields bson.M) error {
	for _, key := range strings.Fields("birthday height physique horoscope statusText hostTier traitLabel headline about") {
		v, _ := input[key].(string)
		fields[key] = v
	}
	for _, key := range []string{"age", "completion", "profileFormVersion"} {
		fields[key] = base.Count(input[key])
	}
	fields["languages"] = base.ProfileStrings(input["languages"])
	fields["profileDetails"] = details(input)
	fields["impressions"] = storedImpressions(doc(input["impressions"]))
	updated := maps.Clone(u)
	maps.Copy(updated, fields)
	if input["age"] == nil {
		delete(updated, "age")
	}
	score, err := affinity.AbsoluteUser(ctx, db, updated)
	if err != nil {
		return err
	}
	fields["affinity"] = score
	return nil
}

func (ProfileWriter) Saved(ctx context.Context, a base.Accounts, p *base.Principal, body, result bson.M, extended, completingRegistration bool) error {
	if completingRegistration && p.User["profileStatus"] != "onboarding" && p.User["status"] == "A" {
		if err := notifications.MemberJoined(ctx, a.Roles(), p.User); err != nil {
			return err
		}
	}
	if err := affinity.UserChanged(ctx, a.DB, p.User); err != nil {
		return err
	}
	if err := load(ctx, a, p, result); err != nil {
		return err
	}
	for _, key := range []string{"counterOverrides", "filterCount", "filterPreferences"} {
		delete(result, key)
	}
	if extended {
		_, err := SaveExperiences(ctx, a.DB, p.User, list(body["experienceEntries"]))
		return err
	}
	return nil
}

func storedImpressions(input bson.M) bson.M {
	if input == nil {
		return nil
	}
	result := bson.M{}
	for _, role := range []string{"host", "member"} {
		s := doc(input[role])
		if s == nil {
			continue
		}
		out := bson.M{}
		for _, key := range strings.Fields("unreadCount peopleMet totalEvents repeatCount noShowCount") {
			if n, ok := s[key].(float64); ok {
				out[key] = int32(n)
			}
		}
		if n, ok := s["averageRating"].(float64); ok {
			out["averageRating"] = n
		}
		for _, key := range strings.Fields("vibeBadges personalityBadges categoryBadges") {
			out[key] = base.ProfileStrings(s[key])
		}
		traits := bson.A{}
		for _, v := range list(s["personalityTraits"]) {
			row := doc(v)
			id, label := text(row, "id"), text(row, "label")
			if idx := resolveTrait(id, label); idx >= 0 {
				id = definitions[idx].id
				label = definitions[idx].label
			}
			if id != "" && label != "" {
				traits = append(traits, bson.M{"id": id, "label": label, "percent": base.Count(row["percent"]), "evidenceCount": base.Count(row["evidenceCount"]), "lastRatedAtIso": text(row, "lastRatedAtIso")})
			}
		}
		out["personalityTraits"] = traits
		result[role] = out
	}
	return result
}
