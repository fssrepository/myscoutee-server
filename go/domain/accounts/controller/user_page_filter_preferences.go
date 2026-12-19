package controller

import (
	"encoding/json"
	"errors"
	"net/http"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/document"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
)

func pageFilters(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var input struct {
		Page    string                        `json:"pageKey"`
		Filters *document.EventExploreFilters `json:"filters"`
	}
	if r.Method == http.MethodGet {
		input.Page = r.URL.Query().Get("pageKey")
	} else if json.NewDecoder(r.Body).Decode(&input) != nil || input.Filters == nil {
		w.WriteHeader(400)
		return
	}
	id, _ := p.User["userId"].(string)
	if id == "" {
		w.WriteHeader(401)
		return
	}
	result, err := service.PageFilter(r.Context(), a.DB, id, input.Page, input.Filters)
	if errors.Is(err, service.ErrPageFilter) {
		w.WriteHeader(400)
	} else if err != nil {
		w.WriteHeader(503)
	} else if result != nil {
		bootstrap.JSON(w, 200, result)
	}
}
