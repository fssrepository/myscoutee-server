package controller

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"net/http"
	"strconv"
	"strings"
)

func RegisterAffinityGraph(mux *http.ServeMux, authn *auth.Auth) {
	handle := authn.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		v := r.URL.Query()
		q := affinity.GraphQuery{LayoutVersion: v.Get("layoutVersion"), ComponentID: v.Get("componentId"), UserID: r.PathValue("userId")}
		for k, dst := range map[string]**float64{"minWeight": &q.MinWeight, "maxWeight": &q.MaxWeight} {
			if raw := v.Get(k); raw != "" {
				n, err := strconv.ParseFloat(raw, 64)
				if err != nil {
					w.WriteHeader(400)
					return
				}
				*dst = &n
			}
		}
		var limit int
		for k, dst := range map[string]*int{"depth": &q.Depth, "forestLevel": &q.ForestLevel, "limit": &limit, "offset": &q.Offset, "z": &q.Z, "x": &q.X, "y": &q.Y} {
			if raw := v.Get(k); raw != "" {
				n, err := strconv.ParseInt(raw, 10, 32)
				if err != nil {
					w.WriteHeader(400)
					return
				}
				*dst = int(n)
			}
		}
		if v.Get("limit") != "" {
			q.Limit = &limit
		}
		ctx := r.Context()
		actor, status := admin.ResolveAdmin(ctx, a, p, v.Get("adminUserId"))
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		view := r.URL.Path[strings.LastIndexByte(r.URL.Path, '/')+1:]
		out, err := affinity.QueryGraph(ctx, a.DB, actor.Group, view, q)
		if err != nil {
			w.WriteHeader(500)
			return
		}
		bootstrap.JSON(w, 200, out)
	})
	for _, path := range []string{"full", "meta", "forests", "tiles", "members/{userId}/neighborhood"} {
		mux.HandleFunc("GET /admin/affinity-graph/"+path, handle)
	}
	mux.HandleFunc("POST /admin/affinity-graph/layout/rebuild", handle)
}
