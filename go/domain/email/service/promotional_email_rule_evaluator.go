package service

import (
	"maps"
	"strconv"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func countryCode(user bson.M) string {
	code, ok := strings.CutPrefix(stageText(user, "partitionKey"), "country:")
	if !ok {
		return ""
	}
	return strings.ToUpper(strings.TrimSpace(code))
}

func qualifies(user, rule bson.M, now time.Time) bool {
	status := strings.ToUpper(stageText(user, "status"))
	profile := strings.ToLower(util.FirstNonBlank(stageText(user, "profileStatus"), "public"))
	if status == "D" || status == "I" || profile == "deleted" || profile == "inactive" || rule["requirePublicProfile"] == true && profile != "public" {
		return false
	}
	if targets, ok := rule["countryCodes"].(bson.A); ok {
		code := countryCode(user)
		matched := true
		for _, item := range targets {
			if t, ok := item.(string); ok && strings.TrimSpace(t) != "" {
				matched = strings.EqualFold(strings.TrimSpace(t), code)
				if matched {
					break
				}
			}
		}
		if !matched {
			return false
		}
	}
	matches := func(key string, value int) bool {
		low, high := "min"+key, "max"+key
		return (rule[low] == nil || value >= accounts.Count(rule[low])) && (rule[high] == nil || value <= accounts.Count(rule[high]))
	}
	activity, _ := user["activities"].(bson.M)
	if !matches("ProfileCompletion", accounts.Count(user["completion"])) || !matches("EventCount", accounts.Count(activity["events"])) || !matches("HostingCount", accounts.Count(activity["hosting"])) {
		return false
	}
	inactive := rule["minInactiveDays"] != nil || rule["maxInactiveDays"] != nil
	devices, _ := user["devices"].(bson.A)
	var latest *time.Time
	for _, item := range devices {
		device, _ := item.(bson.M)
		if rule["requireMissingRegisteredDevice"] == true && device["notificationsEnabled"] != false && (stageText(device, "firebaseToken") != "" || stageText(device, "huaweiToken") != "") {
			return false
		}
		if inactive {
			seen := util.ParseInstant(stageText(device, "lastSeenAtIso"))
			if seen == nil {
				seen = util.ParseInstant(stageText(device, "lastRegisteredAtIso"))
			}
			latest = util.MaxInstant(latest, seen)
		}
	}
	if latest == nil {
		return rule["maxInactiveDays"] == nil
	}
	return matches("InactiveDays", max(0, int((now.UnixMilli()-latest.UnixMilli())/86400000)))
}

func campaignVariables(rule, user bson.M, base string, countries, branding map[string]string, labels messageLabels) map[string]string {
	name := stageText(user, "name")
	first, _, _ := strings.Cut(name, " ")
	first = util.FirstNonBlank(first, labels["email.campaign.greeting"])
	city := util.FirstNonBlank(stageText(user, "city"), labels["email.campaign.area"])
	code := countryCode(user)
	country := util.FirstNonBlank(countries[code], code, labels["email.campaign.country"])
	completion := strconv.Itoa(accounts.Count(user["completion"]))
	key := stageText(rule, "ruleKey")
	url := util.FirstNonBlank(stageText(rule, "ctaPath"), "game")
	if !strings.HasPrefix(url, "http://") && !strings.HasPrefix(url, "https://") {
		url = base + "/" + strings.TrimPrefix(url, "/")
	}
	if strings.Contains(url, "?") {
		url += "&"
	} else {
		url += "?"
	}
	url += "utm_source=email&utm_medium=promotional&utm_campaign=" + key
	vars := map[string]string{"firstName": first, "fullName": name, "city": city, "countryCode": code, "countryName": country, "completion": completion, "ctaUrl": url, "ruleKey": key,
		"user_id": stageText(user, "userId"), "user_name": name, "user_first_name": first, "user_email": stageText(user, "email"), "user_city": city, "user_country_code": code, "user_country_name": country, "completion_percent": completion, "profile_completion": completion, "cta_url": url, "campaign_rule_key": key}
	overrides, _ := rule["templateVariables"].(bson.M)
	for k := range overrides {
		field := strings.TrimPrefix(strings.TrimSpace(k), "@")
		if len(field) > 4 && strings.HasPrefix(field, "{{") && strings.HasSuffix(field, "}}") {
			field = strings.TrimSpace(field[2 : len(field)-2])
		}
		if field != "" {
			vars[field] = stageText(overrides, k)
		}
	}
	maps.Copy(vars, branding)
	label := strings.ReplaceAll(labels["email.campaign.open"], "{product}", vars["productName"])
	for _, k := range []string{"cta_label", "ctaLabel"} {
		if vars[k] != "" && !strings.EqualFold(vars[k], "open") {
			label = vars[k]
			break
		}
	}
	vars["cta_label"], vars["ctaLabel"] = label, label
	return vars
}
