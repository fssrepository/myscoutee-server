package service

import (
	"context"
	"fmt"
	"regexp"
	"strconv"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	help "github.com/fssrepository/myscoutee-base/server/go/domain/help/controller"
	"github.com/fssrepository/myscoutee-base/server/go/domain/help/document"
	content "github.com/fssrepository/myscoutee-server/go/domain/content/service"
	"github.com/fssrepository/myscoutee-server/go/domain/help/dto"
)

const revisions = document.HelpCenterRevisionCollection
const history = "helpCenterAudit"

type HelpCenter struct {
	DB        *mongo.Database
	Languages help.Config
	Group     *string
	Kind      string
	Actor     string
	Message   func(string) string
	Record    func(string, string)
}

type revisionScope struct{ lang, label, key string }

func (s HelpCenter) scope(lang, key string) revisionScope {
	lang = s.Languages.Language(lang, "")
	if s.Kind != "explanation" {
		key = ""
	}
	return revisionScope{lang, s.Languages.Languages[lang], strings.TrimSpace(key)}
}
func (s HelpCenter) match(v revisionScope) bson.M {
	filter := bson.M{"baseGroupId": s.Group, "documentType": s.Kind, "lang": v.lang}
	if v.key != "" {
		filter["contextKey"] = v.key
	}
	return filter
}

var slugGaps = regexp.MustCompile("[^a-z0-9]+")

func slug(value string) string {
	return strings.Trim(slugGaps.ReplaceAllString(strings.ToLower(value), "-"), "-")
}
func (s HelpCenter) sections(items []document.HelpCenterSection) ([]map[string]any, error) {
	sections := make([]map[string]any, 0, len(items))
	ids := make(map[string]int, len(items))
	for i, x := range items {
		x.Title = strings.TrimSpace(x.Title)
		if x.Title == "" {
			x.Title = fmt.Sprintf("%s section %d", strings.ToUpper(s.Kind[:1])+s.Kind[1:], i+1)
		}
		base := slug(x.ID)
		if base == "" {
			base = slug(x.Title)
		}
		if base == "" {
			base = "section-" + strconv.Itoa(i+1)
		}
		id := base
		for ids[id] != 0 {
			ids[base]++
			id = base + "-" + strconv.Itoa(ids[base])
		}
		ids[id] = 1
		x.ID = id
		html, err := content.CleanHelpHTML(x.ContentHTML)
		if err != nil {
			return nil, err
		}
		if html == "" {
			continue
		}
		x.ContentHTML = html
		sections = append(sections, help.ProjectSection(x, s.Kind))
	}
	return sections, nil
}

// A system screen is reserved across languages and workspaces. Check the
// optional source revision in the same query, even for a newly created draft.
func (s HelpCenter) editable(ctx context.Context, key, source string) int {
	var clauses bson.A
	if key != "" {
		clauses = append(clauses, bson.M{"documentType": "explanation", "contextKey": key})
	}
	if source != "" {
		clauses = append(clauses, bson.M{"_id": store.MongoID(source)})
	}
	if len(clauses) == 0 {
		return 200
	}
	err := s.DB.Collection(revisions).FindOne(ctx, bson.M{"isSystem": true, "$or": clauses}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if err == mongo.ErrNoDocuments {
		return 200
	}
	if err != nil {
		return 500
	}
	return 403
}

type target struct {
	ID      store.MongoID `bson:"_id"`
	Version int32
	Lang    string
	Key     string `bson:"contextKey"`
	Active  bool
	System  bool `bson:"isSystem"`
}

func (s HelpCenter) create(ctx context.Context, q dto.RevisionSave, v revisionScope) (target, int) {
	c := s.DB.Collection(revisions)
	sections, err := s.sections(q.Sections)
	if err != nil {
		return target{}, 400
	}
	now := util.ISO(time.Now())
	trim := strings.TrimSpace
	row := bson.M{"_id": bson.NewObjectID(), "baseGroupId": s.Group, "documentType": s.Kind, "lang": v.lang, "languageLabel": v.label, "contextKey": v.key, "active": false, "isSystem": false, "summary": trim(q.Summary), "description": trim(q.Description), "headerColor": help.HeaderColor(q.HeaderColor), "presentation": help.Presentation(s.Kind, q.Presentation), "sections": sections, "createdDate": now, "updatedDate": now, "createdUser": s.Actor, "updatedUser": s.Actor}
	filter := s.match(v)
	opts := options.FindOne().SetSort(bson.D{{Key: "version", Value: -1}}).SetProjection(bson.M{"version": 1, "_id": 0})
	for attempt := 0; attempt < 5; attempt++ {
		var last struct{ Version int32 }
		if err = c.FindOne(ctx, filter, opts).Decode(&last); err != nil && err != mongo.ErrNoDocuments {
			return target{}, 500
		}
		next := max(0, last.Version) + 1
		title := trim(q.Title)
		if title == "" {
			title = fmt.Sprintf("%s revision v%d", strings.ToUpper(s.Kind[:1])+s.Kind[1:], next)
		}
		row["version"], row["title"] = next, title
		if _, err = c.InsertOne(ctx, row); err == nil {
			return target{ID: store.MongoID(row["_id"].(bson.ObjectID).Hex()), Version: next}, 200
		}
		if !mongo.IsDuplicateKeyError(err) {
			return target{}, 500
		}
	}
	return target{}, 500
}

func (s HelpCenter) Execute(ctx context.Context, action, id string, q dto.RevisionSave) (bson.M, int) {
	if s.Kind == "privacy" {
		s.Group = nil
	}
	c := s.DB.Collection(revisions)
	v := s.scope(q.Lang, q.ContextKey)
	var current target
	var source string
	if action == "create" {
		if s.Kind == "explanation" && v.key == "" {
			return nil, 400
		}
		source = strings.TrimSpace(q.BaseRevisionID)
	} else if action != "" {
		filter := bson.M{"_id": store.MongoID(strings.TrimSpace(id)), "documentType": s.Kind, "baseGroupId": s.Group}
		err := c.FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"version": 1, "isSystem": 1, "lang": 1, "active": 1, "contextKey": 1})).Decode(&current)
		if err == mongo.ErrNoDocuments {
			return nil, 404
		}
		if err != nil {
			return nil, 500
		}
		if current.System {
			return nil, 403
		}
		v = s.scope(current.Lang, current.Key)
	}
	if code := s.editable(ctx, v.key, source); code != 200 {
		return nil, code
	}
	fields, err := help.GuideFields(ctx, s.DB, v.key)
	if err != nil {
		return nil, 500
	}
	if action == "create" && v.key != "" && len(fields) == 0 {
		return nil, 400
	}
	if action != "" {
		match := s.match(v)
		match["isSystem"] = bson.M{"$ne": true}
		var event string
		switch action {
		case "create":
			event = "content.revision.saved"
			var code int
			current, code = s.create(ctx, q, v)
			if code != 200 {
				return nil, code
			}
		case "activate":
			event = "content.revision.activated"
			// Only the old active record and its replacement can change.
			match["$or"] = bson.A{bson.M{"active": true}, bson.M{"_id": current.ID}}
			changes := bson.M{"active": bson.M{"$eq": bson.A{"$_id", bson.M{"$literal": current.ID}}}, "contextKey": bson.M{"$literal": v.key}, "languageLabel": v.label}
			if _, err = c.UpdateMany(ctx, match, bson.A{bson.M{"$set": changes}}); err != nil {
				return nil, 500
			}
		case "delete":
			event = "content.revision.deleted"
			match["_id"] = current.ID
			removed, e := c.DeleteOne(ctx, match)
			if e != nil {
				return nil, 500
			}
			if removed.DeletedCount == 0 {
				return nil, 404
			}
			if current.Active {
				delete(match, "_id")
				opts := options.FindOneAndUpdate().SetSort(bson.D{{Key: "version", Value: -1}}).SetProjection(bson.M{"_id": 1})
				err = c.FindOneAndUpdate(ctx, match, bson.M{"$set": bson.M{"active": true, "contextKey": v.key, "languageLabel": v.label}}, opts).Err()
				if err != nil && err != mongo.ErrNoDocuments {
					return nil, 500
				}
			}
		default:
			return nil, 400
		}
		if err := s.audit(ctx, v, current, action, source); err != nil {
			return nil, 500
		}
		if s.Record != nil {
			s.Record(event, string(current.ID))
		}
	}
	return s.state(ctx, v, fields)
}
