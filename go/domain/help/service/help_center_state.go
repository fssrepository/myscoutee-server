package service

import (
	"context"
	"strconv"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	help "github.com/fssrepository/myscoutee-base/server/go/domain/help/controller"
	"github.com/fssrepository/myscoutee-base/server/go/domain/help/document"
)

func (s HelpCenter) audit(ctx context.Context, v revisionScope, item target, action, source string) error {
	key := "admin.help.audit." + action
	if source != "" {
		key += ".from"
	}
	message := strings.ReplaceAll(s.Message(key), "{{version}}", strconv.Itoa(int(item.Version)))
	if source != "" {
		message = strings.ReplaceAll(message, "{{source}}", source)
	}
	_, err := s.DB.Collection(history).InsertOne(ctx, bson.M{"baseGroupId": s.Group, "documentType": s.Kind, "lang": v.lang, "languageLabel": v.label, "revisionId": string(item.ID), "version": item.Version, "action": action, "createdDate": util.ISO(time.Now()), "actorUserId": s.Actor, "message": message})
	return err
}

type auditEntry struct {
	ID       store.MongoID `bson:"_id"`
	Revision string        `bson:"revisionId"`
	Version  int32
	Action   string
	Actor    string `bson:"actorUserId"`
	Created  string `bson:"createdDate"`
	Message  string
}

func (s HelpCenter) state(ctx context.Context, v revisionScope, fields []map[string]any) (bson.M, int) {
	filter := s.match(v)
	filter["isSystem"] = bson.M{"$ne": true}
	rows, err := store.Find[document.HelpCenterRevision](ctx, s.DB.Collection(revisions), filter, options.Find().SetSort(bson.D{{Key: "version", Value: -1}}))
	if err != nil {
		return nil, 500
	}
	var active any
	list := make([]map[string]any, len(rows))
	for i := range rows {
		row := &rows[i]
		key := ""
		if s.Kind == "explanation" {
			key = strings.TrimSpace(row.ContextKey)
		}
		list[i] = help.ProjectRevision(row, s.Kind, v.lang, v.label, key)
		if active == nil && row.Active != nil && *row.Active {
			active = list[i]
		}
	}
	// Java shows the history for this document type and language across screens.
	trail, err := store.Find[auditEntry](ctx, s.DB.Collection(history), bson.M{"baseGroupId": s.Group, "documentType": s.Kind, "lang": v.lang}, options.Find().SetSort(bson.D{{Key: "createdDate", Value: -1}}))
	if err != nil {
		return nil, 500
	}
	var system map[string]bool
	if len(trail) != 0 {
		ids := make(map[store.MongoID]bool, len(trail))
		for _, item := range trail {
			ids[store.MongoID(item.Revision)] = true
		}
		for _, row := range rows {
			delete(ids, row.ID)
		}
		if len(ids) > 0 {
			missing := make([]store.MongoID, 0, len(ids))
			for id := range ids {
				missing = append(missing, id)
			}
			blocked, err := store.Find[target](ctx, s.DB.Collection(revisions), bson.M{"_id": bson.M{"$in": missing}, "baseGroupId": s.Group, "isSystem": true}, options.Find().SetProjection(bson.M{"_id": 1}))
			if err != nil {
				return nil, 500
			}
			system = make(map[string]bool, len(blocked))
			for _, row := range blocked {
				system[string(row.ID)] = true
			}
		}
	}
	audit := make([]bson.M, 0, len(trail))
	trim := strings.TrimSpace
	for _, item := range trail {
		if !system[item.Revision] {
			audit = append(audit, bson.M{"id": string(item.ID), "documentKind": s.Kind, "lang": v.lang, "languageLabel": v.label, "revisionId": trim(item.Revision), "version": item.Version, "action": trim(item.Action), "actorUserId": trim(item.Actor), "createdAtIso": trim(item.Created), "message": trim(item.Message)})
		}
	}
	return bson.M{"revisions": list, "activeRevision": active, "auditTrail": audit, "availableLanguages": []string{}, "guideFields": fields}, 200
}
