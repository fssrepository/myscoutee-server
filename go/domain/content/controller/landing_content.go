package controller

import (
	"cmp"
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	help "github.com/fssrepository/myscoutee-base/server/go/domain/help/controller"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	"github.com/fssrepository/myscoutee-server/go/domain/content/repository"
	"github.com/fssrepository/myscoutee-server/go/domain/content/service"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"math"
	"net/http"
	"slices"
	"strconv"
	"strings"
)

type Landing struct {
	Documents help.Config
	Labels    map[*mongo.Database]*localization.Cache
}

func (l Landing) Register(_ context.Context, mux *http.ServeMux, db bootstrap.Databases) error {
	for _, path := range []string{"/landing/articles", "/landing/content"} {
		mux.HandleFunc("GET "+path, func(w http.ResponseWriter, r *http.Request) {
			q := r.URL.Query()
			var group *string
			if id := q.Get("groupId"); strings.TrimSpace(id) != "" {
				if !slices.Contains(l.Documents.Groups, id) {
					w.WriteHeader(404)
					return
				}
				group = &id
			}
			lang := l.Documents.Language(q.Get("lang"), r.Header.Get("Accept-Language"))
			ideas := service.IdeaPosts{DB: db.For(r), Languages: l.Documents, Group: group}
			if path == "/landing/articles" {
				page, e := strconv.ParseInt(cmp.Or(q.Get("page"), "0"), 10, 32)
				size, f := strconv.ParseInt(cmp.Or(q.Get("pageSize"), "10"), 10, 32)
				if e != nil || f != nil {
					w.WriteHeader(400)
					return
				}
				out, code := ideas.Public(r.Context(), lang, q.Get("cursor"), int32(page), int32(size), false)
				if code != 200 {
					w.WriteHeader(code)
					return
				}
				bootstrap.JSON(w, 200, out)
				return
			}
			result, code := l.content(r.Context(), ideas, lang, r.Header.Get("Accept-Language"), q.Get("latitude"), q.Get("longitude"))
			if code != 200 {
				w.WriteHeader(code)
				return
			}
			bootstrap.JSON(w, 200, result)
		})
	}
	return nil
}

func (l Landing) content(ctx context.Context, ideas service.IdeaPosts, lang, accept, latitude, longitude string) (bson.M, int) {
	var eligibility any
	var err error
	var coords [2]float64
	complete := true
	for i, s := range []string{latitude, longitude} {
		if s == "" {
			complete = false
			continue
		}
		coords[i], err = strconv.ParseFloat(s, 64)
		if err != nil {
			return nil, 400
		}
		if math.IsInf(coords[i], 0) || math.IsNaN(coords[i]) {
			complete = false
		}
	}
	if complete {
		eligibility, err = accounts.LocationEligibility(ctx, ideas.DB, &accounts.Coordinates{Latitude: &coords[0], Longitude: &coords[1]}, l.Labels[ideas.DB], accept)
		if err != nil {
			return nil, 500
		}
	}
	preview, code := ideas.Public(ctx, lang, "", 0, 8, true)
	if code != 200 {
		return nil, code
	}
	var group any
	if ideas.Group != nil {
		group = *ideas.Group
	}
	privacy, err := l.Documents.Active(ctx, ideas.DB, "privacy", lang, "", group)
	if err != nil {
		return nil, 500
	}
	terms, err := l.Documents.Active(ctx, ideas.DB, "terms", lang, "", group)
	if err != nil {
		return nil, 500
	}
	countries, err := platform.SupportedCountries(ctx, ideas.DB)
	if err != nil {
		return nil, 500
	}
	slides, err := repository.Slides(ctx, ideas.DB, ideas.Group)
	if err != nil {
		return nil, 500
	}
	return bson.M{"privacy": privacy, "terms": terms, "ideas": preview["records"], "ideasTotal": preview["total"], "loginAvailability": eligibility, "supportedCountries": countries, "groupId": group, "slides": slides}, 200
}
