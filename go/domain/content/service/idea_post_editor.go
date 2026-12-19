package service

import (
	"cmp"
	"context"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/api"
	images "github.com/fssrepository/myscoutee-base/server/go/domain/media/dto"
	storage "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/content/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/content/mapper"
	"github.com/fssrepository/myscoutee-server/go/domain/content/repository"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func ideaImages(primary string, urls []string) []string {
	out := make([]string, 0, min(len(urls)+1, 24))
	seen := map[string]bool{}
	add := func(raw string) {
		v := strings.TrimSpace(raw)
		if v != "" && !seen[v] {
			out = append(out, v)
			seen[v] = true
		}
	}
	add(primary)
	for _, ref := range urls {
		add(ref)
		if len(out) >= 24 {
			break
		}
	}
	return out
}
func ownsArticleUpload(group, owner string, demo bool) bool {
	namespace := ""
	if demo {
		namespace = "public/demo/"
	} else if strings.HasPrefix(group, "private/") {
		namespace = "private/"
	}
	id, ok := strings.CutPrefix(group, namespace+"images/"+owner+"/image/")
	return ok && owner != "" && id != "" && !strings.Contains(id, "/")
}

func removedImages(before bson.M, urls, removed []string) map[string]string {
	keep := map[string]bool{}
	for _, url := range urls {
		if k := media.ManagedImageSetGroupKey(url); k != "" {
			keep[k] = true
		}
	}
	primary, _ := before["imageUrl"].(string)
	previous := ideaImages(primary, accounts.ProfileStrings(before["imageUrls"]))
	deleted := map[string]string{}
	for _, list := range [][]string{previous, removed} {
		for _, url := range list {
			k := media.ManagedImageSetGroupKey(url)
			if k != "" && !keep[k] && deleted[k] == "" {
				deleted[k] = url
			}
		}
	}
	return deleted
}

func ideaExcerpt(text string) string {
	text = strings.Join(strings.Fields(text), " ")
	units, end := 0, 0
	for i, r := range text {
		units++
		if r > 0xffff {
			units++
		}
		if units > 180 {
			return strings.TrimSpace(text[:end]) + "…"
		}
		if units <= 179 {
			end = i + len(string(r))
		}
	}
	return text
}

func (s IdeaPosts) Save(ctx context.Context, q dto.IdeaPostSave, actor string, mediaStore storage.Storage) (bson.M, int) {
	c := s.DB.Collection(repository.Ideas)
	id, key := strings.TrimSpace(q.ID), strings.TrimSpace(q.ContentKey)
	lang := s.Languages.Language(q.Lang, "")
	var lookup bson.M
	if id != "" {
		lookup = bson.M{"_id": store.MongoID(id)}
	} else if key != "" {
		lookup = bson.M{"contentKey": key, "lang": lang, "workspaceGroupId": s.Group}
	}
	var row bson.M
	if lookup != nil {
		err := c.FindOne(ctx, lookup).Decode(&row)
		if err != nil && err != mongo.ErrNoDocuments {
			return nil, 500
		}
		if err == nil && !sameIdeaGroup(row, s.Group) {
			return nil, 403
		}
	}
	exists := row != nil
	if !exists {
		row = bson.M{}
	}
	prior := func(k string) string { v, _ := row[k].(string); return v }
	now := time.Now()
	stamp := util.ISO(now)
	if key == "" {
		key = cmp.Or(strings.TrimSpace(prior("contentKey")), mapper.ContentKey(cmp.Or(id, reviewID(row))))
		if key == "" {
			key = "idea-" + strconv.FormatInt(now.UnixMilli(), 10)
		}
	}
	if !exists {
		if id == "" {
			id = bson.NewObjectID().Hex()
		}
		row["_id"] = id
	}
	if strings.TrimSpace(prior("createdDate")) == "" {
		row["createdDate"], row["createdUser"] = stamp, actor
	}
	urls := ideaImages(q.ImageURL, q.ImageURLs)
	deleted := removedImages(row, urls, q.RemovedImageURLs)
	unchanged := len(deleted) == 0 && q.ContentHTML == prior("contentHtml")
	html, excerpt := q.ContentHTML, strings.TrimSpace(q.Excerpt)
	if !unchanged || excerpt == "" {
		clean, plain, err := cleanIdeaHTML(html, deleted)
		if err != nil {
			return nil, 400
		}
		if !unchanged {
			html = clean
		}
		if excerpt == "" {
			excerpt = plain
		}
	}
	if q.ImageDetails == nil && len(urls) > 0 && row["imageDetails"] != nil {
		raw, e := bson.Marshal(row["imageDetails"])
		if e != nil || bson.Unmarshal(raw, &q.ImageDetails) != nil {
			return nil, 500
		}
	}
	details, e := images.NormalizeImageDetails(q.ImageDetails, urls)
	if e != nil {
		return nil, 400
	}
	fields, e := shared.Document(details)
	if e != nil {
		return nil, 400
	}
	submitted := strings.TrimSpace(q.SubmittedAtISO)
	if instant := util.ParseExactInstant(submitted); instant != nil {
		submitted = util.ISO(*instant)
	}
	row["submittedAtIso"] = cmp.Or(submitted, strings.TrimSpace(prior("submittedAtIso")), stamp)
	row["contentKey"], row["lang"], row["languageLabel"] = key, lang, s.Languages.Languages[lang]
	row["title"], row["excerpt"], row["contentHtml"] = cmp.Or(strings.TrimSpace(q.Title), "Untitled idea"), ideaExcerpt(excerpt), html
	row["imageUrl"], row["imageDetails"] = "", fields
	if len(urls) > 0 {
		row["imageUrl"] = urls[0]
	}
	refs := make(bson.A, len(urls))
	for i, u := range urls {
		refs[i] = u
	}
	row["imageUrls"] = refs
	row["featured"], row["published"], row["trashed"] = q.Featured, q.Published == nil || *q.Published, false
	row["trashedAtIso"], row["trashedByUserId"] = nil, nil
	row["updatedDate"], row["updatedUser"] = stamp, actor
	row["workspaceGroupId"] = nil
	if s.Group != nil {
		row["workspaceGroupId"] = *s.Group
	}
	savedID := reviewID(row)
	row["_id"] = store.MongoID(savedID)
	if exists {
		result, err := c.ReplaceOne(ctx, bson.M{"_id": row["_id"], "workspaceGroupId": s.Group}, row)
		if err != nil || result.MatchedCount == 0 {
			return nil, 500
		}
	} else if _, err := c.InsertOne(ctx, row); err != nil {
		return nil, 500
	}
	row["_id"] = savedID
	if len(deleted) > 0 {
		owner := media.StorageSegment(actor)
		for group, ref := range deleted {
			if !ownsArticleUpload(group, owner, mediaStore.Demo) {
				continue
			}
			if err := mediaStore.Delete(ctx, ref); err != nil {
				return nil, 500
			}
		}
	}
	return mapper.IdeaPost(row, s.Languages), 200
}
func sameIdeaGroup(row bson.M, group *string) bool {
	if group == nil {
		return row["workspaceGroupId"] == nil
	}
	return row["workspaceGroupId"] == *group
}

func (s IdeaPosts) Trash(ctx context.Context, id, actor string, trash bool) (bson.M, int) {
	id = strings.TrimSpace(id)
	if id == "" {
		return nil, 400
	}
	c := s.DB.Collection(repository.Ideas)
	now := util.ISO(time.Now())
	values := bson.M{"updatedUser": actor, "updatedDate": now, "featured": false, "published": false, "trashed": trash, "trashedAtIso": nil, "trashedByUserId": nil}
	if trash {
		values["trashedAtIso"], values["trashedByUserId"] = now, actor
	}
	var row bson.M
	key := store.MongoID(id)
	err := c.FindOneAndUpdate(ctx, bson.M{"_id": key, "workspaceGroupId": s.Group}, bson.M{"$set": values}, options.FindOneAndUpdate().SetReturnDocument(options.After)).Decode(&row)
	if err == mongo.ErrNoDocuments {
		err = c.FindOne(ctx, bson.M{"_id": key}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
		if err == mongo.ErrNoDocuments {
			return nil, 404
		}
		if err == nil {
			return nil, 403
		}
	}
	if err != nil {
		return nil, 500
	}
	return mapper.IdeaPost(row, s.Languages), 200
}
