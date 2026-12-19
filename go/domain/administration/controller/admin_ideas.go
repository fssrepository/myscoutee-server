package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	help "github.com/fssrepository/myscoutee-base/server/go/domain/help/controller"
	storage "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
	"github.com/fssrepository/myscoutee-server/go/domain/content/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/content/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"io"
	"net/http"
	"strconv"
	"strings"
)

func contentAuthor(a account.Accounts, p *account.Principal, requested string) string {
	if author := strings.TrimSpace(requested); author != "" {
		return author
	}
	if a.Config.FirebaseEnabled() {
		return strings.TrimSpace(p.Email)
	}
	return "admin"
}

func RegisterIdeas(mux *http.ServeMux, authn *auth.Auth, languages help.Config, store storage.ObjectStore, client redis.Client) {
	handle := authn.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		params := r.URL.Query()
		requested := params.Get("adminUserId")
		var q dto.IdeaPostSave
		if r.Method != http.MethodGet {
			if err := json.NewDecoder(r.Body).Decode(&q); err != nil && err != io.EOF {
				w.WriteHeader(400)
				return
			}
			requested = q.ActorUserID
		}
		ctx := r.Context()
		actor, status := admin.ResolveAdmin(ctx, a, p, requested)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		posts := service.IdeaPosts{DB: a.DB, Languages: languages, Group: actor.Group}
		if r.Method == http.MethodGet {
			var size *int32
			if params.Has("pageSize") {
				v := int32(10)
				if raw := params.Get("pageSize"); raw != "" {
					n, err := strconv.ParseInt(raw, 10, 32)
					if err != nil {
						w.WriteHeader(400)
						return
					}
					v = int32(n)
				}
				size = &v
			}
			out, code := posts.Admin(ctx, params.Get("lang"), params.Get("status"), params.Get("cursor"), size)
			if code != 200 {
				w.WriteHeader(code)
				return
			}
			bootstrap.JSON(w, 200, out)
			return
		}
		author := contentAuthor(a, p, requested)
		var post bson.M
		event := "article.saved"
		if id := r.PathValue("postId"); id != "" {
			trash := r.Method == http.MethodDelete
			event = "article.restored"
			if trash {
				event = "article.deleted"
			}
			post, status = posts.Trash(ctx, id, author, trash)
		} else {
			post, status = posts.Save(ctx, q, author, storage.Storage{Store: store, Demo: a.Demo, Operator: true})
		}
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		id, _ := post["id"].(string)
		telemetry.Record(ctx, client, a.Demo, actor.Group, api.AdminTelemetryEvent{EventKey: event, Domain: "content", EntityID: id, ActorUserID: author})
		bootstrap.JSON(w, 200, post)
	})
	mux.HandleFunc("GET /admin/ideas", handle)
	mux.HandleFunc("POST /admin/ideas", handle)
	mux.HandleFunc("DELETE /admin/ideas/{postId}", handle)
	mux.HandleFunc("POST /admin/ideas/{postId}/restore", handle)
}
