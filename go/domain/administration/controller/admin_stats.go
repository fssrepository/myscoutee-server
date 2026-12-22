package controller

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"net/http"
)

func RegisterStats(mux *http.ServeMux, authn *auth.Auth, labels map[*mongo.Database]*localization.Cache) {
	handle := authn.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		ctx := r.Context()
		q := r.URL.Query()
		actor, status := admin.ResolveAdmin(ctx, a, p, q.Get("adminUserId"))
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		var data any
		var err error
		if r.URL.Path == "/admin/monitoring" {
			data, err = admin.MonitoringState(ctx, a.DB, actor.Group, q.Get("filter"))
		} else {
			accept := r.Header.Get("Accept-Language")
			messages := labels[a.DB].Messages(ctx, accept)
			data, err = admin.StatsDashboard(ctx, a.DB, actor.Group, func(key string) string {
				if value := messages.RequestMessage(accept, key); value != nil {
					return *value
				}
				return ""
			})
		}
		if err != nil {
			w.WriteHeader(http.StatusInternalServerError)
			return
		}
		bootstrap.JSON(w, 200, data)
	})
	mux.HandleFunc("GET /admin/stats", handle)
	mux.HandleFunc("GET /admin/monitoring", handle)
}
