package controller

import (
	"cmp"
	"encoding/json"
	"net/http"
	"strconv"
	"strings"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	admin "github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	content "github.com/fssrepository/myscoutee-server/go/domain/content/service"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/service"
)

func Register(mux *http.ServeMux, a *auth.Auth, client redis.Client) {
	mux.HandleFunc("POST /groups/report", a.Require(report(client)))
	mux.HandleFunc("GET /groups", a.Require(read))
	mux.HandleFunc("POST /groups", a.Require(save))
	mux.HandleFunc("GET /groups/workspaces", a.Require(workspaces))
	mux.HandleFunc("POST /groups/join", a.Require(join))
	mux.HandleFunc("GET /groups/{id}", a.Require(read))
	mux.HandleFunc("POST /groups/sync", a.Require(read))
}

func read(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	params := r.URL.Query()
	var q dto.Query
	sync := r.Method == "POST"
	if sync {
		if json.NewDecoder(r.Body).Decode(&q) != nil {
			w.WriteHeader(400)
			return
		}
	} else {
		if !params.Has("userId") {
			w.WriteHeader(400)
			return
		}
		if r.PathValue("id") == "" {
			n, err := strconv.ParseInt(cmp.Or(params.Get("pageSize"), "20"), 10, 32)
			if err != nil {
				w.WriteHeader(400)
				return
			}
			q = dto.Query{Bucket: cmp.Or(params.Get("bucket"), "explore"), Sort: params.Get("sort"), Category: params.Get("category"), Limit: int32(n), Cursor: params.Get("cursor")}
		}
	}
	result, status := service.Read(r.Context(), a.DB, p.User, q, r.PathValue("id"), sync)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func join(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var cmd struct {
		GroupID string `json:"groupId"`
	}
	if json.NewDecoder(r.Body).Decode(&cmd) != nil || cmd.GroupID == "" {
		w.WriteHeader(400)
		return
	}
	result, status := service.Join(r.Context(), a.DB, p.User, cmd.GroupID, a.Roles().Outbox)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func workspaces(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	if !r.URL.Query().Has("userId") {
		w.WriteHeader(400)
		return
	}
	result, status := service.Workspaces(r.Context(), a.DB, p.User)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func report(client redis.Client) auth.AuthHandler {
	return func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		var cmd struct {
			GroupID string `json:"groupId"`
			Details string `json:"details"`
		}
		if json.NewDecoder(r.Body).Decode(&cmd) != nil || cmd.GroupID == "" {
			w.WriteHeader(400)
			return
		}
		ctx := r.Context()
		actor, status := service.Actor(ctx, a.DB, p.User)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		uid, _ := actor["userId"].(string)
		g, _, status := service.VisibleGroup(ctx, a.DB, cmd.GroupID, uid)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		if g["ownerUserId"] == uid {
			w.WriteHeader(403)
			return
		}
		details := strings.TrimSpace(cmd.Details)
		if n := util.Length(details); n < 12 || n > 2000 {
			w.WriteHeader(400)
			return
		}
		id, err := content.SubmitGroupReport(ctx, a.DB, uid, cmd.GroupID, details, g)
		if err != nil {
			w.WriteHeader(503)
			return
		}
		if id != "" {
			telemetry.Record(ctx, client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: "report.submitted", Domain: "moderation", EntityID: id, ActorUserID: uid})
		}
		w.WriteHeader(200)
	}
}

func save(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var cmd dto.Save
	if json.NewDecoder(r.Body).Decode(&cmd) != nil {
		w.WriteHeader(400)
		return
	}
	result, status := service.Save(r.Context(), a.DB, p.User, cmd, content.RegisterGroup)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}
