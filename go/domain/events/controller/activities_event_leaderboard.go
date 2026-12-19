package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"net/http"
	"strings"
)

func registerLeaderboard(mux *http.ServeMux, a *auth.Auth) {
	mux.HandleFunc("GET /activities/events/leaderboard", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		q := r.URL.Query()
		if !q.Has("eventId") || !q.Has("subEventId") {
			w.WriteHeader(400)
			return
		}
		result, err := service.Leaderboard(r.Context(), accounts.DB, p.User, strings.TrimSpace(q.Get("eventId")), strings.TrimSpace(q.Get("subEventId")))
		if err != nil {
			w.WriteHeader(503)
			return
		}
		bootstrap.JSON(w, 200, result)
	}))
	mux.HandleFunc("POST /activities/events/leaderboard/entry", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		var req dto.EventLeaderboardEntryUpsertRequest
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		result, code := service.UpsertLeaderboardEntry(r.Context(), accounts.DB, p.User, req, LifecycleWork())
		if code != 200 {
			w.WriteHeader(code)
			return
		}
		bootstrap.JSON(w, 200, result)
	}))
}
