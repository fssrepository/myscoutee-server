package service

import (
	"context"
	"maps"
	"net/http"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"

	base "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	email "github.com/fssrepository/myscoutee-server/go/domain/email/service"
)

func doc(v any) bson.M                 { d, _ := v.(bson.M); return d }
func text(d bson.M, key string) string { s, _ := d[key].(string); return strings.TrimSpace(s) }
func list(v any) bson.A                { items, _ := v.(bson.A); return items }

func details(u bson.M) bson.A {
	result := bson.A{}
	for _, v := range list(u["profileDetails"]) {
		g := doc(v)
		title := text(g, "title")
		if title == "" {
			continue
		}
		rows := bson.A{}
		for _, item := range list(g["rows"]) {
			row := doc(item)
			key := text(row, "labelKey")
			if key == "" {
				continue
			}
			privacy := text(row, "privacy")
			if key == "profile.gender" {
				privacy = "Public"
			} else if privacy == "Hosts" {
				privacy = "Private"
			}
			rows = append(rows, bson.M{"labelKey": key, "value": text(row, "value"), "privacy": privacy, "options": base.ProfileStrings(row["options"])})
		}
		result = append(result, bson.M{"title": title, "rows": rows})
	}
	return result
}

func preferences(ctx context.Context, db *mongo.Database, u bson.M) (*dto.UserGameFilterPreferences, error) {
	saved, err := repository.Preferences(ctx, db, text(u, "userId"))
	if err != nil || saved != nil {
		return saved, err
	}
	minAge, maxAge, minCm, maxCm := int32(18), int32(120), int32(40), int32(250)
	value := &dto.UserGameFilterPreferences{AgeMin: &minAge, AgeMax: &maxAge, HeightMinCm: &minCm, HeightMaxCm: &maxCm}
	switch text(u, "gender") {
	case "man":
		value.Genders = []string{"woman"}
	case "woman":
		value.Genders = []string{"man"}
	}
	value.Normalize()
	return value, nil
}

func Read(ctx context.Context, accounts base.Accounts, p *base.Principal, r *http.Request, result bson.M) error {
	if p.User != nil && strings.TrimSpace(r.URL.Query().Get("userId")) == "" {
		if err := email.TouchUserActivity(ctx, accounts.DB, p.User); err != nil {
			return err
		}
	}
	if err := load(ctx, accounts, p, result); err != nil {
		return err
	}
	if r.URL.Path != "/auth/me/profile-ext" {
		return nil
	}
	account := p.User
	if id := text(p.User, "accountUserId"); id != "" {
		var err error
		account, err = accounts.FindUser(ctx, id)
		if err != nil {
			return err
		}
	}
	if account == nil || account["accountUserId"] != nil {
		return mongo.ErrNoDocuments
	}
	return extended(ctx, accounts, p, r, result, account)
}

func profileFields(u, result bson.M) {
	for _, key := range strings.Fields("birthday height physique horoscope statusText hostTier traitLabel") {
		result[key] = text(u, key)
	}
	result["age"] = base.Count(u["age"])
	result["profileFormVersion"] = base.Count(u["profileFormVersion"])
	result["affinity"] = u["affinity"]
	result["languages"] = base.ProfileStrings(u["languages"])
	result["profileDetails"] = details(u)
}

func GameCard(u bson.M) bson.M {
	p := base.Principal{User: u, Operator: u["operator"] == true}
	value := p.Profile("")
	profileFields(u, value)
	value["activities"] = activities(u)
	delete(value, "counterOverrides")
	for _, key := range []string{"impressions", "interfaceMode", "notificationPreferences"} {
		value[key] = nil
	}
	return value
}

func load(ctx context.Context, accounts base.Accounts, p *base.Principal, result bson.M) error {
	u := p.User
	profileFields(u, result)
	result["filterPreferences"] = nil
	result["impressions"] = nil
	account := u
	if id := text(u, "accountUserId"); id != "" {
		var err error
		account, err = accounts.FindUser(ctx, id)
		if err != nil {
			return err
		}
	}
	if u != nil {
		filter, err := preferences(ctx, accounts.DB, u)
		if err != nil {
			return err
		}
		result["filterPreferences"] = filter
		result["impressions"], err = impressions(ctx, accounts.DB, u)
		if err != nil {
			return err
		}
	} else if p.Operator {
		result["hostTier"] = "Operator"
		result["statusText"] = "Operator workspace"
	}
	activity := activities(u)
	menu := menuCounters(u, account, activity)
	result["activities"] = activity
	result["counterOverrides"] = menu
	result["filterCount"] = menu["game"]
	return nil
}

func menuCounters(u, account, activity bson.M) bson.M {
	menu := maps.Clone(activity)
	if text(u, "accountUserId") != "" {
		shared := activities(account)
		for _, key := range strings.Fields("cars accommodation supplies tickets contacts asset notifications contactRequestsPending") {
			menu[key] = shared[key]
		}
	}
	menu["menuCounters"] = moduleCounters(u, account, menu)
	return menu
}

func QueryMenuCounters(ctx context.Context, a base.Accounts, uid string) (bson.M, error) {
	u, err := a.FindUser(ctx, uid)
	if err != nil {
		return nil, err
	}
	parent := u
	if id := text(u, "accountUserId"); id != "" {
		parent, err = a.FindUser(ctx, id)
		if err != nil {
			return nil, err
		}
	}
	return menuCounters(u, parent, activities(u)), nil
}
