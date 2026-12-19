package controller

import (
	"encoding/json"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	"net/http"
	"strconv"
	"strings"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/service"
)

const resourcePath = "/activities/events/subevent-resources"

func registerResources(mux *http.ServeMux, a *auth.Auth) {
	mux.HandleFunc("GET "+resourcePath, a.Require(resourceState))
	mux.HandleFunc("GET "+resourcePath+"/scope", a.Require(resourceScope))
	mux.HandleFunc("POST "+resourcePath+"/replace", a.Require(replaceResources))
	mux.HandleFunc("POST "+resourcePath+"/remove-assignment", a.Require(removeAssignment))
	mux.HandleFunc("POST "+resourcePath+"/read", a.Require(markResourceRead))
	mux.HandleFunc("GET "+resourcePath+"/contributions", a.Require(contributions))
}

func markResourceRead(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var q shared.ActivitySubEventResourceReadRequest
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	result, code := service.MarkResourceRead(r.Context(), a.DB, p.User, q)
	if code != 200 {
		w.WriteHeader(code)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func contributions(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	if !q.Has("ownerId") || !q.Has("subEventId") || !q.Has("assetOwnerUserId") || !q.Has("assetId") {
		w.WriteHeader(400)
		return
	}
	page, size := 0, 12
	for key, dst := range map[string]*int{"page": &page, "pageSize": &size} {
		if raw := q.Get(key); raw != "" {
			n, err := strconv.ParseInt(raw, 10, 32)
			if err != nil {
				w.WriteHeader(400)
				return
			}
			*dst = int(n)
		}
	}
	result, code := service.SupplyContributions(r.Context(), a.DB, p.User, strings.TrimSpace(q.Get("ownerId")), strings.TrimSpace(q.Get("subEventId")), strings.TrimSpace(q.Get("assetId")), page, size)
	if code != 200 {
		w.WriteHeader(code)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func resourceState(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	if !q.Has("ownerId") || !q.Has("subEventId") || !q.Has("assetOwnerUserId") {
		w.WriteHeader(400)
		return
	}
	target := strings.TrimSpace(q.Get("assetOwnerUserId"))
	rows, code := service.ReferencedAssets(assets.ReferencedAssetDetails).States(r.Context(), a.DB, p.User, strings.TrimSpace(q.Get("ownerId")), strings.TrimSpace(q.Get("subEventId")), &target)
	if code != 200 || len(rows) == 0 {
		w.WriteHeader(code)
		return
	}
	bootstrap.JSON(w, 200, rows[0])
}

func resourceScope(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	if !q.Has("ownerId") || !q.Has("subEventId") || !q.Has("viewerUserId") {
		w.WriteHeader(400)
		return
	}
	scope, code := service.ReferencedAssets(assets.ReferencedAssetDetails).Scope(r.Context(), a.DB, p.User, strings.TrimSpace(q.Get("ownerId")), strings.TrimSpace(q.Get("subEventId")))
	if code != 200 {
		w.WriteHeader(code)
		return
	}
	bootstrap.JSON(w, 200, scope)
}

func resourceChanges(a account.Accounts) service.ResourceChanges {
	return assets.ResourceChanges(a.DB, a.Roles().Outbox, profiles.RefreshAssetCounters)
}

func removeAssignment(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var q shared.ActivitySubEventAssetRemovalRequest
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	result, err := resourceChanges(a).RemoveAssignment(r.Context(), p.User, q)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if result == nil {
		w.WriteHeader(200)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func replaceResources(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var q dto.ActivitySubEventResourceState
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	result, code := resourceChanges(a).Replace(r.Context(), p.User, q)
	if code != 200 || result == nil {
		w.WriteHeader(code)
		return
	}
	bootstrap.JSON(w, 200, result)
}
