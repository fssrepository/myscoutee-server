package controller

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/community/service"
	"net/http"
)

func providers(w http.ResponseWriter, r *http.Request, a account.Accounts, _ *account.Principal) {
	items, status := service.AvailableProviders(r.Context(), a.DB)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, items)
}
