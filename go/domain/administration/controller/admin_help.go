package controller

import (
	"encoding/json"
	"io"
	"net/http"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	help "github.com/fssrepository/myscoutee-base/server/go/domain/help/controller"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
	"github.com/fssrepository/myscoutee-server/go/domain/help/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/help/service"
)

func RegisterHelp(mux *http.ServeMux, authn *auth.Auth, languages help.Config, client redis.Client) {
	for _, kind := range []string{"help", "privacy", "terms", "explanation"} {
		handle := authn.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
			var q dto.RevisionSave
			id := r.PathValue("revisionId")
			action := ""
			if r.Method == http.MethodGet {
				params := r.URL.Query()
				q.ActorUserID, q.Lang, q.ContextKey = params.Get("adminUserId"), params.Get("lang"), params.Get("contextKey")
			} else {
				if err := json.NewDecoder(r.Body).Decode(&q); err != nil && err != io.EOF {
					w.WriteHeader(400)
					return
				}
				switch {
				case r.Method == http.MethodDelete:
					action = "delete"
				case id != "":
					action = "activate"
				default:
					action = "create"
				}
			}
			ctx := r.Context()
			actor, code := admin.ResolveAdmin(ctx, a, p, q.ActorUserID)
			if code != 200 {
				w.WriteHeader(code)
				return
			}
			author := contentAuthor(a, p, q.ActorUserID)
			group := actor.Group
			if kind == "privacy" {
				group = nil
			}
			center := service.HelpCenter{DB: a.DB, Languages: languages, Kind: kind, Actor: author, Group: group,
				Message: func(key string) string {
					if text := authn.RequestMessage(a.DB, r, key); text != nil {
						return *text
					}
					return ""
				},
				Record: func(event, id string) {
					telemetry.Record(ctx, client, a.Demo, group, api.AdminTelemetryEvent{EventKey: event, Domain: "content", EntityID: id, ActorUserID: author})
				}}
			result, status := center.Execute(ctx, action, id, q)
			if status != 200 {
				w.WriteHeader(status)
				return
			}
			bootstrap.JSON(w, 200, result)
		})
		path := "/admin/" + kind
		mux.HandleFunc("GET "+path, handle)
		mux.HandleFunc("POST "+path+"/revisions", handle)
		mux.HandleFunc("POST "+path+"/revisions/{revisionId}/activate", handle)
		mux.HandleFunc("DELETE "+path+"/revisions/{revisionId}", handle)
	}
}
