package service

import (
	"cmp"
	"context"
	"regexp"
	"strconv"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/affinity/dto"
)

const configs = "affinityConfigs"

var updatedSummary = regexp.MustCompile("(?i)^Updated[[:space:]]+([^[:space:]]+[[:space:]]+)+parameters[.]$")

type AdminParams struct {
	DB     *mongo.Database
	Labels paramLabels
	Group  *string
	Record func(section, kind string, version int32)
	Notify func(section, summary string, version int32) error
}

type configSnapshot struct {
	active   bson.M
	selected bson.M
	latest   int32
	changes  map[string]bson.M
}

func (s AdminParams) key() string {
	if s.Group != nil {
		return *s.Group
	}
	return "default"
}

func paramVersion(row bson.M) int32 { return max(1, int32(number(row["version"], 0))) }

// Keep only the newest metadata per section. The active configuration and
// optional revert source are read in this same pass through the key's versions.
func (s AdminParams) snapshot(ctx context.Context, revert int32) (configSnapshot, error) {
	var result configSnapshot
	facets := bson.M{
		"current": bson.A{bson.M{"$group": bson.M{"_id": nil, "latest": bson.M{"$max": "$version"}, "row": bson.M{"$top": bson.M{"sortBy": bson.D{{Key: "active", Value: -1}, {Key: "version", Value: -1}}, "output": "$$ROOT"}}}}},
		"changes": bson.A{bson.M{"$group": bson.M{"_id": bson.M{"$trim": bson.M{"input": bson.M{"$ifNull": bson.A{"$changedSection", ""}}}}, "row": bson.M{"$first": bson.M{"version": "$version", "changedUser": "$changedUser", "changedDate": "$changedDate", "changedSection": "$changedSection", "changeSummary": "$changeSummary"}}}}},
	}
	if revert > 0 {
		facets["selected"] = bson.A{bson.M{"$match": bson.M{"version": revert}}, bson.M{"$limit": 1}}
	}
	key := s.key()
	cur, err := s.DB.Collection(configs).Aggregate(ctx, bson.A{bson.M{"$match": bson.M{"key": key}}, bson.M{"$sort": bson.M{"version": -1}}, bson.M{"$facet": facets}})
	if err != nil {
		return result, err
	}
	defer cur.Close(ctx)
	var data struct {
		Current []struct {
			Row    bson.M
			Latest int32
		}
		Selected []bson.M
		Changes  []struct {
			Section string `bson:"_id"`
			Row     bson.M
		}
	}
	if cur.Next(ctx) {
		if err := cur.Decode(&data); err != nil {
			return result, err
		}
	} else if cur.Err() != nil {
		return result, cur.Err()
	}
	if len(data.Current) != 0 {
		result.active = data.Current[0].Row
		result.latest = data.Current[0].Latest
	}
	result.active = s.Labels.config(result.active, key)
	if len(data.Selected) != 0 {
		result.selected = s.Labels.config(data.Selected[0], key)
	}
	result.changes = make(map[string]bson.M, len(data.Changes))
	for _, entry := range data.Changes {
		name := entry.Section
		if name == "" {
			name = "seed"
		}
		if prev := result.changes[name]; prev == nil || paramVersion(prev) < paramVersion(entry.Row) {
			result.changes[name] = entry.Row
		}
	}
	return result, nil
}

func (a configSnapshot) meta(key string) bson.M {
	if row := a.changes[key]; row != nil {
		return row
	}
	if row := a.changes["seed"]; row != nil {
		return row
	}
	return a.active
}

func (l paramLabels) describe(row bson.M, key, now string) bson.M {
	summary := field(row, "changeSummary")
	ver := paramVersion(row)
	if summary == "" {
		if field(row, "changedSection") == key {
			summary = l.name("summary.updated." + key)
		} else {
			summary = strings.ReplaceAll(l.name("summary.version"), "{version}", strconv.Itoa(int(ver)))
		}
	}
	summaryKey := ""
	if updatedSummary.MatchString(summary) {
		summaryKey = "admin.params.summary.updated." + key
	} else if summary != "" {
		for _, name := range []string{"initial.seed", "initial.defaults", "matching.raised", "profile.balanced", "events.adjusted", "assets.adjusted"} {
			if summary == l.name("summary."+name) {
				summaryKey = "admin.params.summary." + name
				break
			}
		}
	}
	return bson.M{"version": ver, "changedDate": cmp.Or(field(row, "changedDate"), now), "changedBy": cmp.Or(field(row, "changedUser"), "system"), "summary": summary, "summaryKey": summaryKey}
}

func (s AdminParams) state(a configSnapshot, now string) bson.M {
	sections := make([]bson.M, 0, len(paramSections))
	for _, part := range paramSections {
		row := s.Labels.describe(a.meta(part.key), part.key, now)
		row["key"], row["label"], row["labelKey"] = part.key, s.Labels.name("section."+part.key), "admin.params.section."+part.key
		row["fields"] = s.Labels.fields(part, a.active)
		sections = append(sections, row)
	}
	return bson.M{"sections": sections, "updatedDate": cmp.Or(field(a.active, "changedDate"), now)}
}

func (s AdminParams) history(ctx context.Context, part paramSection, now string) (bson.M, int) {
	// History only needs this section's settings, not the other six sections.
	projection := bson.M{"version": 1, "changedSection": 1, "changedDate": 1, "changedUser": 1, "changeSummary": 1}
	for _, path := range part.paths {
		projection[path] = 1
	}
	filter := bson.M{"key": s.key(), "changedSection": bson.M{"$in": bson.A{part.key, "seed", "", nil}}}
	rows, err := store.Find[bson.M](ctx, s.DB.Collection(configs), filter, options.Find().SetSort(bson.M{"version": -1}).SetProjection(projection))
	if err != nil {
		return nil, 500
	}
	if len(rows) == 0 {
		c, err := s.snapshot(ctx, 0)
		if err != nil {
			return nil, 500
		}
		rows = []bson.M{c.active}
	}
	active := paramVersion(rows[0])
	for _, row := range rows {
		if field(row, "changedSection") == part.key {
			active = paramVersion(row)
			break
		}
	}
	versions := make([]bson.M, 0, len(rows))
	for _, raw := range rows {
		row := s.Labels.describe(raw, part.key, now)
		row["active"], row["configId"] = paramVersion(raw) == active, raw["_id"]
		row["fields"] = s.Labels.fields(part, s.Labels.config(raw, s.key()))
		versions = append(versions, row)
	}
	return bson.M{"sectionKey": part.key, "label": s.Labels.name("section." + part.key), "labelKey": "admin.params.section." + part.key, "versions": versions}, 200
}

func (s AdminParams) Execute(ctx context.Context, action string, q dto.AdminParamsRequest) (bson.M, int) {
	now := util.ISO(time.Now())
	part := section(q.SectionKey)
	if action == "history" {
		return s.history(ctx, part, now)
	}
	var selected int32
	if action == "revert" {
		selected = q.Version
	}
	a, err := s.snapshot(ctx, selected)
	if err != nil {
		return nil, 500
	}
	summary := strings.TrimSpace(q.Summary)
	switch action {
	case "save":
		if !applySection(part, a.active, q.Fields) {
			return nil, 400
		}
		if summary == "" {
			summary = s.Labels.name("summary.updated." + part.key)
		}
	case "revert":
		if selected <= 0 || a.selected == nil || selected == paramVersion(a.meta(part.key)) {
			return s.state(a, now), 200
		}
		for _, path := range part.paths {
			put(a.active, path, at(a.selected, path))
		}
		summary = strings.NewReplacer("{section}", s.Labels.name("section."+part.key), "{version}", strconv.Itoa(int(selected))).Replace(s.Labels.name("summary.reverted"))
	default:
		return s.state(a, now), 200
	}
	row := a.active
	key := s.key()
	id := bson.NewObjectID()
	ver := max(0, a.latest) + 1
	row["_id"], row["key"], row["active"], row["version"] = id, key, true, ver
	row["changedSection"], row["changedDate"], row["changedUser"], row["changeSummary"] = part.key, now, cmp.Or(strings.TrimSpace(q.AdminUserID), "system"), summary
	c := s.DB.Collection(configs)
	// The unique key/version index elects one writer. Never retire a newer version.
	if _, err = c.InsertOne(ctx, row); err != nil {
		if mongo.IsDuplicateKeyError(err) {
			return nil, 409
		}
		return nil, 500
	}
	if a.latest > 0 {
		if _, err = c.UpdateMany(ctx, bson.M{"key": key, "active": true, "version": bson.M{"$lt": ver}}, bson.M{"$set": bson.M{"active": false}}); err != nil {
			return nil, 500
		}
	}
	a.changes[part.key] = row
	if s.Record != nil {
		s.Record(part.key, action, ver)
	}
	delay := int(number(at(row, "jobs.configChangedDebounceSeconds"), 900))
	if err = enqueue(ctx, s.DB, recomputeTarget{kind: "CONFIG", id: key, group: s.Group, actor: strings.TrimSpace(q.AdminUserID), reason: "AFFINITY_CONFIG_CHANGED", configDelay: delay}); err != nil {
		return nil, 500
	}
	if s.Notify != nil {
		if err = s.Notify(part.key, summary, ver); err != nil {
			return nil, 500
		}
	}
	return s.state(a, now), 200
}
