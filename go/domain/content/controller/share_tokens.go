package controller

import (
	"encoding/json"
	"net/http"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/content/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/content/service"
)

func RegisterShareTokens(mux *http.ServeMux, a *auth.Auth) {
	mux.HandleFunc("POST /share-tokens", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, _ *account.Principal) {
		var input *dto.ShareTokenCreateRequest
		if json.NewDecoder(r.Body).Decode(&input) != nil || input == nil {
			w.WriteHeader(400)
			return
		}
		token, err := service.CreateToken(r.Context(), accounts.DB, *input)
		if err != nil {
			w.WriteHeader(503)
			return
		}
		bootstrap.JSON(w, 200, map[string]string{"token": token})
	}))
	mux.HandleFunc("GET /share-tokens/resolve", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, _ *account.Principal) {
		q := r.URL.Query()
		if !q.Has("token") {
			w.WriteHeader(400)
			return
		}
		result, err := service.ResolveToken(r.Context(), accounts.DB, q.Get("token"))
		if err != nil {
			w.WriteHeader(503)
			return
		}
		if result == nil {
			w.WriteHeader(200)
			return
		}
		bootstrap.JSON(w, 200, result)
	}))
}
