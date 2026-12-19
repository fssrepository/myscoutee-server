package controller

import (
	"encoding/json"
	"net/http"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
)

func queryCards(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var query dto.UserGameCardsQueryRequest
	if json.NewDecoder(r.Body).Decode(&query) != nil {
		w.WriteHeader(400)
		return
	}
	result, err := service.QueryCards(r.Context(), a.DB, p.User, query)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}
