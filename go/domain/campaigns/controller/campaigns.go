package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/campaigns/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"net/http"
	"strconv"
)

func Register(mux *http.ServeMux, a *auth.Auth) {
	mux.HandleFunc("POST /campaigns", a.Require(write))
	mux.HandleFunc("POST /campaigns/{id}/action", a.Require(write))
	mux.HandleFunc("GET /campaigns", a.Require(read))
	mux.HandleFunc("GET /campaigns/history", a.Require(read))
	mux.HandleFunc("GET /campaigns/{id}", a.Require(read))
}
func read(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	if !q.Has("userId") {
		w.WriteHeader(400)
		return
	}
	viewer, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	var value bson.M
	if id := r.PathValue("id"); id != "" {
		value, status = service.Detail(r.Context(), a.DB, viewer, id)
	} else {
		history := r.Pattern == "GET /campaigns/history"
		size := 20
		if history {
			if !q.Has("targetUserId") {
				w.WriteHeader(400)
				return
			}
			size = 5
		}
		if raw := q.Get("pageSize"); raw != "" {
			n, err := strconv.ParseInt(raw, 10, 32)
			if err != nil {
				w.WriteHeader(400)
				return
			}
			size = int(n)
		}
		if history {
			value, status = service.History(r.Context(), a.DB, viewer, q.Get("targetUserId"), q.Get("cursor"), size)
		} else {
			value, status = service.Page(r.Context(), a.DB, viewer, service.Query{Scope: q.Get("scope"), Status: q.Get("status"), Search: q.Get("search"), Kind: q.Get("kind"), Category: q.Get("category"), Sort: q.Get("sort"), Cursor: q.Get("cursor"), Size: size})
		}
	}
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, value)
}

func write(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	viewer, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	var value bson.M
	if id := r.PathValue("id"); id != "" {
		var cmd struct{ Action string }
		if json.NewDecoder(r.Body).Decode(&cmd) != nil {
			w.WriteHeader(400)
			return
		}
		value, status = service.Action(r.Context(), a.DB, viewer, id, cmd.Action)
	} else {
		var req service.SaveRequest
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		value, status = service.Save(r.Context(), a.DB, viewer, req)
	}
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, value)
}
