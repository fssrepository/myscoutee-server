package controller

import (
	"cmp"
	"encoding/json"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"io"
	"net/http"
	"strings"
	"sync"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/operator/service"
	"github.com/fssrepository/myscoutee-server/go/domain/registry/config"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func RegisterRegistry(mux *http.ServeMux, a *auth.Auth, labels map[*mongo.Database]*localization.Cache) {
	configs := map[bool]config.Registry{true: config.Load(true), false: config.Load(false)}
	registerReports(mux, a, labels, configs)
	locks := map[bool]*sync.Mutex{true: {}, false: {}}
	handle := a.RequireOperator(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		w.Header().Set("Cache-Control", "no-store")
		var q service.RegistryRequest
		if r.Method == http.MethodPost && strings.HasPrefix(r.URL.Path, "/operator/registry/") {
			if err := json.NewDecoder(r.Body).Decode(&q); err != nil && err != io.EOF {
				bootstrap.Reject(w, r, 400)
				return
			}
		}
		s := service.OperatorRegistry{DB: accounts.DB, Labels: labels[accounts.DB].Messages(r.Context(), r.Header.Get("Accept-Language")), Accept: r.Header.Get("Accept-Language"), Actor: cmp.Or(p.UserID, p.Email, "operator"), Config: configs[accounts.Demo]}
		lock := locks[accounts.Demo]
		lock.Lock()
		var data bson.M
		var code int
		func() {
			defer lock.Unlock()
			switch r.URL.Path {
			case "/operator/claim", "/operator/claim/redeem":
				data, code = claim(s, r, p.User)
			default:
				data, code = handleNetwork(s, r)
			case "/operator/registry":
				data, code = s.Status(r.Context())
			case "/operator/registry/inspect":
				data, code = s.Inspect(r.Context(), q)
			case "/operator/registry/register":
				data, code = s.Register(r.Context(), q)
			case "/operator/registry/disconnect":
				data, code = s.Disconnect(r.Context())
			case "/operator/registry/retry":
				data, code = s.Retry(r.Context())
			case "/operator/registry/confirm":
				data, code = s.Confirm(r.Context(), q)
			}
		}()
		if code != 200 {
			bootstrap.Reject(w, r, code)
			return
		}
		bootstrap.JSON(w, code, data)
	})
	for _, op := range []string{"network/actions", "claim/withdraw", "claim/client-token", "claim/client-token/revoke", "claim/group-link/revoke", "deployment/deactivate", "deployment/reactivate"} {
		mux.HandleFunc("POST /operator/"+op, handle)
	}
	mux.HandleFunc("GET /operator/registry", handle)
	mux.HandleFunc("GET /operator/claim", handle)
	mux.HandleFunc("POST /operator/claim", handle)
	mux.HandleFunc("POST /operator/claim/redeem", handle)
	mux.HandleFunc("GET /operator/announcements", handle)
	mux.HandleFunc("GET /operator/leaderboard", handle)
	mux.HandleFunc("GET /operator/leaderboard/groups/{groupId}/deployments", handle)
	for _, op := range []string{"inspect", "confirm", "register", "retry", "disconnect"} {
		mux.HandleFunc("POST /operator/registry/"+op, handle)
	}
}
