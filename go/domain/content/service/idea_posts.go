package service

import (
	"context"
	"encoding/base64"
	"encoding/json"
	help "github.com/fssrepository/myscoutee-base/server/go/domain/help/controller"
	"github.com/fssrepository/myscoutee-server/go/domain/content/mapper"
	"github.com/fssrepository/myscoutee-server/go/domain/content/repository"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"math"
	"strings"
)

type IdeaPosts struct {
	DB        *mongo.Database
	Languages help.Config
	Group     *string
}

func (s IdeaPosts) articles(rows []bson.M) []bson.M {
	out := make([]bson.M, len(rows))
	for i, r := range rows {
		out[i] = mapper.IdeaPost(r, s.Languages)
	}
	return out
}

func (s IdeaPosts) Public(ctx context.Context, lang, raw string, page, size int32, preview bool) (bson.M, int) {
	var cursor *repository.ArticleCursor
	if raw = strings.TrimSpace(raw); raw != "" {
		encoding := base64.RawURLEncoding
		if strings.HasSuffix(raw, "=") {
			encoding = base64.URLEncoding
		}
		data, err := encoding.DecodeString(raw)
		if err != nil {
			return nil, 400
		}
		parts := strings.Split(string(data), "\n")
		if len(parts) != 3 {
			return nil, 400
		}
		cursor = &repository.ArticleCursor{Lang: s.Languages.SupportedLanguage(parts[0]), Submitted: strings.TrimSpace(parts[1]), ID: strings.TrimSpace(parts[2])}
		if cursor.Lang == "" || cursor.Lang != lang && cursor.Lang != "en" || cursor.ID == "" || cursor.Submitted == "" {
			return nil, 400
		}
		lang = cursor.Lang
	}
	size = max(1, min(50, size))
	rows, total, err := repository.LandingArticles(ctx, s.DB, lang, s.Group, preview, cursor, page, size)
	if err == nil && total == 0 && lang != "en" && cursor == nil {
		lang = "en"
		rows, total, err = repository.LandingArticles(ctx, s.DB, lang, s.Group, preview, nil, page, size)
	}
	if err != nil {
		return nil, 500
	}
	var next any
	if !preview && len(rows) > int(size) {
		rows = rows[:size]
		last := rows[len(rows)-1]
		date, _ := last["submittedAtIso"].(string)
		next = base64.RawURLEncoding.EncodeToString([]byte(lang + "\n" + strings.TrimSpace(date) + "\n" + reviewID(last)))
	}
	return bson.M{"records": s.articles(rows), "total": min(math.MaxInt32, total), "nextCursor": next}, 200
}

func ideaStatus(value string) string {
	switch strings.ToLower(strings.TrimSpace(value)) {
	case "featured":
		return "featured"
	case "published":
		return "published"
	case "draft", "drafts":
		return "drafts"
	case "trash", "trashed":
		return "trashed"
	}
	return "all"
}
func (s IdeaPosts) Admin(ctx context.Context, lang, status, raw string, pageSize *int32) (any, int) {
	lang = s.Languages.Language(lang, "")
	status = ideaStatus(status)
	var size int32
	var cursor *repository.ArticleCursor
	if pageSize != nil {
		size = max(1, min(50, *pageSize))
		if strings.TrimSpace(raw) != "" {
			c := repository.ArticleCursor{}
			if json.Unmarshal([]byte(raw), &c) != nil {
				return nil, 400
			}
			c.Submitted, c.ID = strings.TrimSpace(c.Submitted), strings.TrimSpace(c.ID)
			if strings.TrimSpace(c.Lang) != lang || ideaStatus(c.Status) != status || c.ID == "" || c.Submitted == "" {
				return nil, 400
			}
			cursor = &c
		}
	}
	rows, counts, err := repository.AdminArticles(ctx, s.DB, lang, status, s.Group, cursor, size)
	if err != nil {
		return nil, 500
	}
	if pageSize == nil {
		return s.articles(rows), 200
	}
	var next any
	if len(rows) > int(size) {
		rows = rows[:size]
		last := rows[len(rows)-1]
		date, _ := last["submittedAtIso"].(string)
		raw, _ := json.Marshal(repository.ArticleCursor{Lang: lang, Status: status, Submitted: strings.TrimSpace(date), ID: reviewID(last)})
		next = string(raw)
	}
	for k, n := range counts {
		counts[k] = min(math.MaxInt32, n)
	}
	return bson.M{"records": s.articles(rows), "total": counts[status], "counts": counts, "nextCursor": next}, 200
}
