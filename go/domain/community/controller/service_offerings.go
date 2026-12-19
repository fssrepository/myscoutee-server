package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/community/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/community/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"net/http"
	"strconv"
	"strings"
)

func registerOfferings(mux *http.ServeMux, a *auth.Auth) {
	mux.HandleFunc("POST /service-offerings", a.Require(changeOffering))
	mux.HandleFunc("POST /service-offerings/{id}/action", a.Require(changeOffering))
	mux.HandleFunc("GET /service-offerings", a.Require(offerings))
	mux.HandleFunc("GET /service-offerings/{id}", a.Require(offerings))
}
func offerings(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	if !q.Has("userId") {
		w.WriteHeader(400)
		return
	}
	actor, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	if id := r.PathValue("id"); id != "" {
		item, status := service.OfferingDetail(r.Context(), a.DB, actor, id)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, 200, item)
		return
	}
	query := service.OfferingQuery{Scope: q.Get("scope"), Status: q.Get("status"), Category: q.Get("category"), Search: q.Get("search"), Cursor: q.Get("cursor"), Size: 20}
	if query.Scope == "" {
		query.Scope = "own"
	}
	if query.Status == "" {
		query.Status = "published"
	}
	if raw := q.Get("pageSize"); raw != "" {
		n, e := strconv.ParseInt(raw, 10, 32)
		if e != nil {
			w.WriteHeader(400)
			return
		}
		query.Size = int(n)
	}
	if raw := q.Get("maxDistanceKm"); raw != "" {
		d, e := strconv.ParseFloat(raw, 64)
		if e != nil {
			w.WriteHeader(400)
			return
		}
		query.MaxDistanceKm = &d
	}
	if values, ok := q["serviceIds"]; ok {
		query.ServiceIDs = values
		if len(values) == 1 {
			query.ServiceIDs = strings.Split(values[0], ",")
			for i, id := range query.ServiceIDs {
				query.ServiceIDs[i] = strings.TrimSpace(id)
			}
		}
	}
	result, status := service.OfferingsPage(r.Context(), a.DB, actor, query)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func changeOffering(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	actor, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	var item bson.M
	if id := r.PathValue("id"); id != "" {
		var cmd struct {
			Action  string
			Version *int64
		}
		if json.NewDecoder(r.Body).Decode(&cmd) != nil {
			w.WriteHeader(400)
			return
		}
		item, status = service.OfferingAction(r.Context(), a.DB, actor, id, cmd.Action)
	} else {
		var req dto.SaveOffering
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		item, status = service.SaveOffering(r.Context(), a.DB, actor, req)
	}
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, item)
}
