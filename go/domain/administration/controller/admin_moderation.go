package controller

import (
	"context"
	"encoding/json"
	"io"
	"net/http"

	"go.mongodb.org/mongo-driver/v2/bson"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	devices "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	profile "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/administration/dto"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
	chat "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
	content "github.com/fssrepository/myscoutee-server/go/domain/content/service"
)

func RegisterModeration(mux *http.ServeMux, authn *auth.Auth, state devices.ChatState, observer *account.StatusObserver, client redis.Client) {
	register := func(pattern, action string) {
		mux.HandleFunc(pattern, authn.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
			var input dto.AdminActionRequest
			var reports, feedback string
			if action == "" {
				q := r.URL.Query()
				input.AdminUserID, reports, feedback = q.Get("adminUserId"), q.Get("reportsStatus"), q.Get("feedbackStatus")
			} else if err := json.NewDecoder(r.Body).Decode(&input); err != nil && err != io.EOF {
				w.WriteHeader(400)
				return
			}
			ctx := r.Context()
			actor, status := admin.ResolveAdmin(ctx, a, p, input.AdminUserID)
			if status != 200 {
				w.WriteHeader(status)
				return
			}
			moderation := content.Moderation{DB: a.DB, Actor: actor, RefreshCounters: profile.RefreshSupportCounters, ReportedChat: chat.Reported}
			if action != "" {
				actions := content.ModerationActions{Moderation: moderation, Demo: a.Demo, Redis: client, Outbox: a.Roles().Outbox,
					Profile: func(ctx context.Context, user bson.M, block bool, notice bson.M) (bool, int) {
						return profile.ModerateProfile(ctx, a, user, block, notice, observer)
					},
					Support: func(ctx context.Context, user, notice bson.M, kind string) int {
						_, status := chat.SendAdminSupportMessage(ctx, state.Chats(a.DB, a.Demo, a.Config.FirebaseEnabled(), user), user, notice, kind)
						return status
					},
				}
				id := r.PathValue("id")
				if action == "report" || action == "feedback" {
					status = actions.Resolve(ctx, action == "feedback", id, input)
				} else {
					status = actions.Moderate(ctx, action, id, input)
				}
				if status != 200 {
					w.WriteHeader(status)
					return
				}
			}
			result, err := moderation.Dashboard(ctx, reports, feedback)
			if err != nil {
				w.WriteHeader(503)
				return
			}
			bootstrap.JSON(w, 200, result)
		}))
	}
	register("GET /admin/dashboard", "")
	for _, action := range []string{"warn", "block", "unblock"} {
		register("POST /admin/users/{id}/"+action, action)
	}
	register("POST /admin/reports/{id}/resolve", "report")
	register("POST /admin/feedback/{id}/resolve", "feedback")
}
