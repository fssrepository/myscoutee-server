package service

import (
	"cmp"
	"context"
	"fmt"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	base "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
)

var definitions = [...]struct {
	id, label string
	aliases   []string
}{
	{"social-charmer", "Social Charmer", []string{"social charmer", "the social charmer"}},
	{"deep-thinker", "Deep Thinker", []string{"deep thinker", "the deep thinker"}},
	{"adventurer", "Adventurer", []string{"adventurer", "the adventurer"}},
	{"reliable-one", "Reliable One", []string{"reliable one", "the reliable one", "megbízható", "megbizhato"}},
	{"creative-soul", "Creative Soul", []string{"creative soul", "the creative soul", "kreatív", "kreativ"}},
	{"empath", "Empath", []string{"empath", "the empath", "empatikus"}},
	{"ambitious-go-getter", "Ambitious Go-Getter", []string{"ambitious go-getter", "ambitious go getter", "the ambitious go-getter"}},
	{"playful-spirit", "Playful Spirit", []string{"playful spirit", "the playful spirit"}},
}

var legacyTags = map[string]int{"communication": 0,
	"coordination":           3,
	"host vibe":              0,
	"host reliability":       3,
	"host consistency":       3,
	"host quality":           6,
	"host organization":      3,
	"host communication":     0,
	"host planning":          6,
	"attendee teamwork":      5,
	"attendee reliability":   3,
	"attendee neutrality":    1,
	"attendee fit":           2,
	"attendee trust":         5,
	"attendee compatibility": 0,
	"attendee risk":          6,
	"attendee role-fit":      1}
var badgePattern = regexp.MustCompile(`^(.*?)([0-9]{1,3})%$`)

func resolveTrait(id, label string) int {
	for i, d := range definitions {
		if strings.EqualFold(d.id, id) {
			return i
		}
	}
	token := strings.ToLower(strings.TrimSpace(label))
	words := strings.Fields(token)
	for i := range words {
		key := strings.Join(words[i:], " ")
		for n, d := range definitions {
			if key == d.id || slices.Contains(d.aliases, key) {
				return n
			}
		}
	}
	if i, ok := legacyTags[token]; ok {
		return i
	}
	return -1
}

type trait struct {
	index, score, evidence, percent int
	last                            string
}

type scores [len(definitions)]trait

func (s *scores) add(i, weight, count int, at string) {
	t := &s[i]
	t.index = i
	t.score += weight
	t.evidence += count
	if at != "" && (t.last == "" || util.SortableDate(at) >= util.SortableDate(t.last)) {
		t.last = at
	}
}

func (s *scores) seed(u, section bson.M) bool {
	seeded := false
	for _, item := range list(section["personalityTraits"]) {
		row := doc(item)
		if i := resolveTrait(text(row, "id"), text(row, "label")); i >= 0 {
			s.add(i, max(1, base.Count(row["percent"])), base.Count(row["evidenceCount"]), text(row, "lastRatedAtIso"))
			seeded = true
		}
	}
	if seeded {
		return true
	}
	for _, label := range base.ProfileStrings(section["personalityBadges"]) {
		weight := 1
		if m := badgePattern.FindStringSubmatch(label); m != nil {
			label = m[1]
			weight, _ = strconv.Atoi(m[2])
		}
		if i := resolveTrait("", label); i >= 0 {
			s.add(i, max(1, weight), 0, "")
			seeded = true
		}
	}
	if seeded {
		return true
	}
	dominant := resolveTrait("", text(u, "traitLabel"))
	if dominant < 0 {
		// Objects.hash(userId) over Java UTF-16 code units.
		hash := util.JavaStringHash(text(u, "userId"))
		dominant = ((int(hash+31) % len(s)) + len(s)) % len(s)
	}
	for i := range s {
		s.add(i, 1, 0, "")
	}
	s.add(dominant, 48, 0, "")
	s.add((dominant+2)%len(s), 20, 0, "")
	s.add((dominant+5)%len(s), 12, 0, "")
	return false
}

func (s *scores) merge(answer bson.M) bool {
	seen := map[int]bool{}
	for _, key := range []string{"personalityTraitIds", "tags"} {
		for _, v := range base.ProfileStrings(answer[key]) {
			if i := resolveTrait(v, v); i >= 0 && !seen[i] {
				s.add(i, 18, 1, text(answer, "submittedAtIso"))
				seen[i] = true
			}
		}
	}
	return len(base.ProfileStrings(answer["personalityTraitIds"])) > 0 || len(base.ProfileStrings(answer["tags"])) > 0 || text(answer, "primaryValue") != "" || text(answer, "secondaryValue") != ""
}

func (s *scores) project(out bson.M) {
	ordered := []trait{}
	total := 0
	for _, t := range s {
		if t.score > 0 {
			ordered = append(ordered, t)
			total += t.score
		}
	}
	slices.SortFunc(ordered, func(a, b trait) int {
		return cmp.Or(cmp.Compare(b.score, a.score), cmp.Compare(b.evidence, a.evidence), cmp.Compare(definitions[a.index].label, definitions[b.index].label))
	})
	remaining := 100
	for i, t := range ordered {
		ordered[i].percent = (100*t.score + total/2) / total
		remaining -= ordered[i].percent
	}
	ordered[0].percent = max(0, ordered[0].percent+remaining)
	traits := bson.A{}
	for _, t := range ordered {
		d := definitions[t.index]
		traits = append(traits, bson.M{"id": d.id, "label": d.label, "percent": t.percent, "evidenceCount": t.evidence, "lastRatedAtIso": t.last})
	}
	slices.SortStableFunc(ordered, func(a, b trait) int { return cmp.Compare(b.percent, a.percent) })
	badges := []string{}
	for _, t := range ordered[:min(len(ordered), 3)] {
		badges = append(badges, fmt.Sprintf("%s %d%%", definitions[t.index].label, t.percent))
	}
	out["personalityTraits"] = traits
	out["personalityBadges"] = badges
}

func impressions(ctx context.Context, db *mongo.Database, u bson.M) (bson.M, error) {
	cur, err := db.Collection("feedbackAnswers").Find(ctx, bson.M{"targetUserId": u["userId"]}, options.Find().SetSort(bson.D{{Key: "submittedAtIso", Value: -1}}))
	if err != nil {
		return nil, err
	}
	defer cur.Close(ctx)
	var answers []bson.M
	if err := cur.All(ctx, &answers); err != nil {
		return nil, err
	}
	a := doc(u["activities"])
	n := base.Count
	feedback := doc(a["feedbackCounts"])
	active := map[string]bool{
		"host":   n(a["events"])+n(a["hosting"]) > 0,
		"member": n(a["chats"])+n(a["invitations"])+n(a["tickets"])+n(a["feedback"])+n(feedback["pending"])+n(feedback["feedbacked"])+n(feedback["removed"]) > 0,
	}
	result := bson.M{"host": nil, "member": nil}
	for section, kind := range map[string]string{"host": "event", "member": "attendee"} {
		row := doc(doc(u["impressions"])[section])
		var s scores
		show := s.seed(u, row) || active[section]
		out := bson.M{"unreadCount": row["unreadCount"]}
		if row == nil {
			out["unreadCount"] = 0
		}
		for _, k := range strings.Fields("peopleMet totalEvents repeatCount noShowCount averageRating") {
			out[k] = row[k]
			rating, _ := row[k].(float64)
			show = show || n(row[k]) > 0 || rating > 0
		}
		for _, k := range strings.Fields("vibeBadges categoryBadges personalityBadges") {
			v := base.ProfileStrings(row[k])
			out[k] = v
			show = show || len(v) > 0
		}
		for _, answer := range answers {
			if strings.EqualFold(text(answer, "kind"), kind) {
				show = s.merge(answer) || show
			}
		}
		if show {
			s.project(out)
			result[section] = out
		}
	}
	return result, nil
}
