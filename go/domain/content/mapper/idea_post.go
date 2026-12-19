package mapper

import (
	"cmp"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	help "github.com/fssrepository/myscoutee-base/server/go/domain/help/controller"
	"go.mongodb.org/mongo-driver/v2/bson"
	"strings"
)

func ContentKey(id string) string {
	id = strings.TrimSpace(id)
	for _, suffix := range []string{"-hu", "-de", "-es"} {
		if key, ok := strings.CutSuffix(id, suffix); ok {
			return key
		}
	}
	return id
}

func IdeaPost(row bson.M, config help.Config) bson.M {
	text := func(k string) string { s, _ := row[k].(string); return strings.TrimSpace(s) }
	id := text("_id")
	if oid, ok := row["_id"].(bson.ObjectID); ok {
		id = oid.Hex()
	}
	lang := config.Language(text("lang"), "")
	urls := util.DistinctIDs(accounts.ProfileStrings(row["imageUrls"]))
	if urls == nil {
		urls = []string{}
	}
	return bson.M{"id": id, "contentKey": cmp.Or(text("contentKey"), ContentKey(id)), "lang": lang, "languageLabel": config.Languages[lang],
		"title": cmp.Or(text("title"), "Untitled idea"), "excerpt": text("excerpt"), "contentHtml": text("contentHtml"), "imageUrl": text("imageUrl"), "imageUrls": urls,
		"featured": row["featured"] == true, "published": row["published"] != false, "trashed": row["trashed"] == true,
		"trashedAtIso": text("trashedAtIso"), "trashedByUserId": text("trashedByUserId"), "submittedAtIso": text("submittedAtIso"),
		"createdAtIso": text("createdDate"), "createdByUserId": text("createdUser"), "updatedAtIso": text("updatedDate"), "updatedByUserId": text("updatedUser"),
		"imageDetails": row["imageDetails"], "workspaceGroupId": row["workspaceGroupId"]}
}
