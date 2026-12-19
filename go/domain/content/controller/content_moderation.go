package controller

import (
	"cmp"
	"context"
	"encoding/json"
	"net/http"
	"slices"
	"strconv"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	devices "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	profile "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
	chat "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
	"github.com/fssrepository/myscoutee-server/go/domain/content/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/content/service"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/mapper"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func reviewActor(ctx context.Context, a account.Accounts, p *account.Principal, requested, group string) (dto.Reviewer, int) {
	var denied dto.Reviewer
	if group == "" || slices.Contains(api.BaseIDs, group) && (p.Admin || a.Demo) {
		actor, status := admin.ResolveAdmin(ctx, a, p, requested)
		if group == "" || status == 503 || status == 200 && actor.Group != nil && slices.Contains(api.BaseIDs, *actor.Group) {
			u := actor.User
			return dto.Reviewer{ID: u.ID, Name: u.Name, Initials: u.Initials}, status
		}
	}
	uid, _ := p.User["userId"].(string)
	if uid == "" {
		return denied, 401
	}
	// The /groups routes already use the account. Resolve its membership and
	// workspace profile together without changing the saved selection.
	g, m, selected, code := repository.Workspace(ctx, a.DB, uid, group)
	if code != 0 {
		return denied, code
	}
	if g["lifecycleStatus"] == "under-review" || mapper.Bucket(m) != "hosting" {
		return denied, 403
	}
	id, _ := selected["userId"].(string)
	if id == "" {
		return denied, 403
	}
	name, _ := selected["name"].(string)
	initials, _ := selected["initials"].(string)
	return dto.Reviewer{ID: id, Name: name, Initials: initials}, 200
}

func Review(db *mongo.Database, demo, firebase bool, state devices.ChatState) service.ContentReview {
	return service.ContentReview{DB: db, RefreshAsset: profile.RefreshAssetCounters, RefreshEvent: profile.RefreshEventSourceCounters,
		Notice: func(ctx context.Context, uid string, message bson.M) int {
			var user bson.M
			if err := db.Collection("users").FindOne(ctx, bson.M{"userId": uid}).Decode(&user); err != nil {
				if err == mongo.ErrNoDocuments {
					return 404
				}
				return 503
			}
			_, status := chat.SendAdminSupportMessage(ctx, state.Chats(db, demo, firebase, user), user, message, "warned")
			return status
		},
	}
}

func RegisterContentModeration(mux *http.ServeMux, authn *auth.Auth, chats devices.ChatState) {
	for _, prefix := range []string{"/admin/content-moderation", "/groups/{groupId}/content-moderation"} {
		register := func(method, path string) {
			mux.HandleFunc(method+" "+prefix+path, authn.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
				ctx := r.Context()
				group, id := r.PathValue("groupId"), r.PathValue("id")
				params := r.URL.Query()
				var settings dto.SaveSettings
				var decision dto.Decision
				var requested string
				switch path {
				case "/settings":
					if json.NewDecoder(r.Body).Decode(&settings) != nil {
						w.WriteHeader(400)
						return
					}
					requested = settings.AdminUserID
				case "/{id}/decision":
					if json.NewDecoder(r.Body).Decode(&decision) != nil {
						w.WriteHeader(400)
						return
					}
					requested = decision.AdminUserID
				default:
					if !params.Has("adminUserId") {
						w.WriteHeader(400)
						return
					}
					requested = params.Get("adminUserId")
				}
				actor, status := reviewActor(ctx, a, p, requested, group)
				if status != 200 {
					w.WriteHeader(status)
					return
				}
				var value any
				switch path {
				case "":
					size, err := strconv.ParseInt(cmp.Or(params.Get("pageSize"), "10"), 10, 32)
					if err != nil {
						w.WriteHeader(400)
						return
					}
					value, status = service.ModerationPage(ctx, a.DB, group, cmp.Or(params.Get("category"), "all"), cmp.Or(params.Get("status"), "under-review"), params.Get("cursor"), int(size))
				case "/state":
					var err error
					value, err = service.Snapshot(ctx, a.DB, group)
					if err != nil {
						status = 503
					}
				case "/settings":
					value, status = service.SaveModerationSettings(ctx, a.DB, group, settings)
				case "/{id}/decision":
					value, status = Review(a.DB, a.Demo, a.Config.FirebaseEnabled(), chats).Decide(ctx, group, id, decision, actor)
				case "/{id}/detail":
					value, status = service.ModerationDetail(ctx, a.DB, group, id)
				}
				if status != 200 || value == nil {
					w.WriteHeader(status)
					return
				}
				bootstrap.JSON(w, 200, value)
			}))
		}
		register("GET", "")
		register("GET", "/state")
		register("POST", "/settings")
		register("POST", "/{id}/decision")
		register("GET", "/{id}/detail")
	}
}
