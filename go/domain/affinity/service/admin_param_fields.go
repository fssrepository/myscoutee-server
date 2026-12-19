package service

import (
	"github.com/fssrepository/myscoutee-server/go/domain/affinity/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"math"
	"strconv"
	"strings"
)

var strategies = []string{"linear", "exponential", "bucketed"}

type paramLabels map[string]string

func (l paramLabels) name(key string) string { return l["admin.params."+key] }

func section(key string) paramSection {
	normalized := strings.ToLower(strings.TrimSpace(key))
	for _, s := range paramSections {
		if s.key == normalized {
			return s
		}
	}
	return paramSections[0]
}

func (f paramField) path() string {
	if f.key == "distance.strategy" || f.key == "distance.multiplier" {
		return f.key
	}
	if f.max != 0 {
		return strings.Replace(f.key, "jobs.process.", "jobs.", 1)
	}
	return f.key + ".multiplier"
}
func at(row bson.M, path string) any {
	for {
		key, rest, found := strings.Cut(path, ".")
		if !found {
			return row[key]
		}
		row = object(row[key])
		path = rest
	}
}
func put(row bson.M, path string, value any) {
	for {
		key, rest, found := strings.Cut(path, ".")
		if !found {
			row[key] = value
			return
		}
		child := object(row[key])
		if child == nil {
			child = bson.M{}
			row[key] = child
		}
		row, path = child, rest
	}
}

func defaultRules(rules []affinityRule, group string) bson.A {
	list := make(bson.A, len(rules))
	for i, r := range rules {
		name := group
		if r.key == "experience" {
			name = "experience"
		}
		rule := bson.M{"group": name, "field": r.key, "multiplier": r.weight, "strategy": r.strategy}
		if r.label != "" {
			rule["labelKey"] = r.label
		}
		list[i] = rule
	}
	return list
}

// Constructors in AffinityConfig supply job and notification defaults even
// when a persisted version only overrides a few individual fields.
func (l paramLabels) config(row bson.M, key string) bson.M {
	create := len(row) == 0
	if create {
		row = bson.M{"key": key, "active": true, "version": int32(1), "changedSection": "seed", "changeSummary": l.name("summary.initial.defaults"),
			"profileRules": defaultRules(standardFields, "profile"), "impressionRules": defaultRules(standardImpressions, "traits")}
	}
	for _, s := range paramSections {
		if !create && s.key != "notifications" && s.key != "jobs" {
			continue
		}
		for _, f := range s.fields {
			if f.group == "policy" {
				continue
			}
			path := f.path()
			if at(row, path) != nil {
				continue
			}
			switch {
			case f.key == "distance.strategy":
				put(row, path, "linear")
			case f.max != 0:
				put(row, path, int32(f.initial))
			default:
				put(row, path, f.initial)
			}
		}
	}
	return row
}

func (l paramLabels) fields(s paramSection, row bson.M) []bson.M {
	result := make([]bson.M, 0, len(s.fields))
	appendField := func(key, label, group, groupKey, strategy string, value, txt, unit any, readOnly bool) {
		strategyKey := ""
		if strategy != "" {
			strategyKey = "admin.params.strategy." + strategy
		}
		kind := "number"
		opts := []bson.M{}
		if readOnly || key == "distance.strategy" {
			kind = "text"
			unit = nil
		}
		if key == "distance.strategy" {
			for _, name := range strategies {
				opts = append(opts, bson.M{"value": name, "label": l.name("strategy." + name), "labelKey": "admin.params.strategy." + name})
			}
		}
		result = append(result, bson.M{"key": key, "label": label, "labelKey": "admin.params.field." + key, "group": group, "groupKey": "admin.params.group." + groupKey,
			"valueType": kind, "numberValue": value, "textValue": txt, "unit": unit, "options": opts, "strategy": strategy, "strategyKey": strategyKey, "readOnly": readOnly})
	}
	if s.key == "profile" {
		for _, prefix := range []string{"profileRules", "impressionRules"} {
			for i, raw := range entries(row[prefix]) {
				rule := object(raw)
				label := field(rule, "labelKey")
				if label == "" {
					label = field(rule, "field")
				}
				if label == "" {
					label = l.name("rule") + " " + strconv.Itoa(i+1)
				}
				group := field(rule, "group")
				segment := groupSegment(group)
				if group == "" {
					segment = "profile.fields"
					if prefix == "impressionRules" {
						segment = "traits"
					}
					group = l.name("group." + segment)
				}
				appendField(prefix+"."+strconv.Itoa(i), label, group, segment, field(rule, "strategy"), rule["multiplier"], nil, "x", false)
			}
		}
	}
	for _, f := range s.fields {
		var value, txt any
		strategy := ""
		switch {
		case f.group == "policy":
			txt = l.name("policy." + strings.TrimPrefix(f.key, "jobs.policy."))
		case f.key == "distance.strategy":
			txt = at(row, f.key)
			strategy, _ = txt.(string)
		default:
			value = at(row, f.path())
		}
		appendField(f.key, l.name("field."+f.key), l.name("group."+f.group), f.group, strategy, value, txt, f.unit, f.group == "policy")
	}
	return result
}

func groupSegment(group string) string {
	var result strings.Builder
	gap, lower := false, false
	for _, c := range group {
		upper := c >= 'A' && c <= 'Z'
		if !upper && !(c >= '0' && c <= '9' || c >= 'a' && c <= 'z') {
			gap = true
			lower = false
			continue
		}
		if result.Len() > 0 && (gap || upper && lower) {
			result.WriteByte('.')
		}
		gap = false
		lower = !upper
		if upper {
			c += 'a' - 'A'
		}
		result.WriteRune(c)
	}
	return result.String()
}

func applySection(s paramSection, row bson.M, items []dto.AdminParamField) bool {
	byKey := make(map[string]dto.AdminParamField, len(items))
	for _, v := range items {
		byKey[strings.TrimSpace(v.Key)] = v
	}
	if s.key == "profile" {
		for _, prefix := range []string{"profileRules", "impressionRules"} {
			for i, raw := range entries(row[prefix]) {
				if n := byKey[prefix+"."+strconv.Itoa(i)].NumberValue; n != nil && object(raw) != nil {
					object(raw)["multiplier"] = *n
				}
			}
		}
	}
	for _, f := range s.fields {
		item, ok := byKey[f.key]
		if !ok || f.group == "policy" {
			continue
		}
		if f.key == "distance.strategy" {
			strategy := strings.ToLower(strings.TrimSpace(item.TextValue))
			switch strategy {
			case "linear", "exponential", "bucketed":
				put(row, f.key, strategy)
			default:
				return false
			}
			continue
		}
		if n := item.NumberValue; n != nil {
			if f.max > 0 {
				put(row, f.path(), int32(min(float64(f.max), max(float64(f.min), math.Floor(*n+0.5)))))
			} else {
				put(row, f.path(), *n)
			}
		}
	}
	return true
}
