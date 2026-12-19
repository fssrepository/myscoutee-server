package controller

import (
	"encoding/json"
	"net/http"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
)

func Register(mux *http.ServeMux, authn *auth.Auth) {
	registerContacts(mux, authn)
	mux.HandleFunc("POST /game-cards/query", authn.Require(queryCards))
	mux.HandleFunc("POST /activities/events/following", authn.Require(following))
	mux.HandleFunc("GET /activities/events/following/members", authn.Require(following))
	mux.HandleFunc("POST /auth/me/realtime/long-poll", authn.Require(realtime))
	mux.HandleFunc("GET /auth/me/experiences", authn.Require(experiences))
	mux.HandleFunc("POST /auth/me/experiences", authn.Require(experiences))
	mux.HandleFunc("POST /auth/me/filter-preferences", authn.Require(saveFilters))
	mux.HandleFunc("GET /auth/me/page-filter-preferences", authn.Require(pageFilters))
	mux.HandleFunc("POST /auth/me/page-filter-preferences", authn.Require(pageFilters))
}

func saveFilters(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var input dto.UserFilterPreferencesRequest
	if json.NewDecoder(r.Body).Decode(&input) != nil {
		w.WriteHeader(400)
		return
	}
	id, _ := p.User["userId"].(string)
	if err := repository.SavePreferences(r.Context(), a.DB, id, input.FilterPreferences); err != nil {
		w.WriteHeader(503)
	}
}

func realtime(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var query struct{ UserID, Cursor string }
	if json.NewDecoder(r.Body).Decode(&query) != nil {
		w.WriteHeader(400)
		return
	}
	result, err := service.Realtime(r.Context(), a, p, query.Cursor)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if result != nil {
		bootstrap.JSON(w, 200, result)
	}
}
