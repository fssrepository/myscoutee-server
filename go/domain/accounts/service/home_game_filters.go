package service

import (
	"slices"
	"strconv"
	"strings"

	base "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func filterKey(s string) string { return strings.ToLower(strings.TrimSpace(s)) }
func traitFilterKey(s string) string {
	s = filterKey(s)
	if i := resolveTrait(s, s); i >= 0 {
		return definitions[i].id
	}
	return s
}

func includesFilter(values []string, value string) bool {
	if len(values) == 0 {
		return true
	}
	key := filterKey(value)
	return slices.ContainsFunc(values, func(v string) bool { return filterKey(v) == key })
}
func intersectsFilter(values, fields []string) bool {
	return len(values) == 0 || slices.ContainsFunc(fields, func(v string) bool { return strings.TrimSpace(v) != "" && includesFilter(values, v) })
}
func matchesGameFilters(u bson.M, p *dto.UserGameFilterPreferences) bool {
	if p == nil {
		return true
	}
	within := func(n int32, low, high *int32) bool { return (low == nil || n >= *low) && (high == nil || n <= *high) }
	if !within(int32(decimal(u["age"])), p.AgeMin, p.AgeMax) {
		return false
	}
	digits := strings.Map(func(c rune) rune {
		if c >= '0' && c <= '9' {
			return c
		}
		return -1
	}, text(u, "height"))
	if height, err := strconv.ParseInt(digits, 10, 32); err == nil && !within(max(40, min(250, int32(height))), p.HeightMinCm, p.HeightMaxCm) {
		return false
	}
	if !includesFilter(p.Physiques, text(u, "physique")) || !includesFilter(p.Horoscopes, text(u, "horoscope")) || !intersectsFilter(p.Languages, base.ProfileStrings(u["languages"])) {
		return false
	}
	if len(p.TraitLabels) > 0 {
		key := traitFilterKey(text(u, "traitLabel"))
		if !slices.ContainsFunc(p.TraitLabels, func(v string) bool { return traitFilterKey(v) == key }) {
			return false
		}
	}
	fields := map[string]string{}
	for _, group := range list(u["profileDetails"]) {
		for _, row := range list(doc(group)["rows"]) {
			key := filterKey(text(doc(row), "labelKey"))
			if _, exists := fields[key]; !exists {
				fields[key] = text(doc(row), "value")
			}
		}
	}
	gender, ok := fields["profile.gender"]
	if !ok {
		gender = text(u, "gender")
	}
	return includesFilter(p.Genders, gender) &&
		intersectsFilter(p.Interests, strings.Split(fields["profile.details.interest"], ",")) &&
		intersectsFilter(p.Values, strings.Split(fields["profile.details.values"], ",")) &&
		includesFilter(p.Smoking, fields["profile.details.smoking"]) &&
		includesFilter(p.Drinking, fields["profile.details.drinking"]) &&
		includesFilter(p.Workout, fields["profile.details.workout"]) &&
		includesFilter(p.Pets, fields["profile.details.pets"]) &&
		includesFilter(p.FamilyPlans, fields["profile.details.familyplans"]) &&
		includesFilter(p.Children, fields["profile.details.children"]) &&
		includesFilter(p.LoveStyles, fields["profile.details.lovestyle"]) &&
		includesFilter(p.CommunicationStyles, fields["profile.details.communicationstyle"]) &&
		includesFilter(p.SexualOrientations, fields["profile.details.sexualorientation"]) &&
		includesFilter(p.Religions, fields["profile.details.religion"])
}
