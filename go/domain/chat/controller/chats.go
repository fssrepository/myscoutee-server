package controller

import (
	"encoding/json"
	"net/http"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	"github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	chats "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
)

func RegisterChats(mux *http.ServeMux, auth *auth.Auth, state chat.ChatState) {
	mux.HandleFunc("GET /activities/chats/{chatId}/shared-messages", auth.Require(func(w http.ResponseWriter, r *http.Request, a service.Accounts, p *service.Principal) {
		q := r.URL.Query()
		if !q.Has("userId") {
			w.WriteHeader(400)
			return
		}
		result, status := chats.SharedMessages(r.Context(), state.Chats(a.DB, a.Demo, a.Config.FirebaseEnabled(), p.User), r.PathValue("chatId"), q.Get("kind"))
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, 200, result)
	}))
	mux.HandleFunc("POST /activities/chats/{chatId}/members", auth.Require(func(w http.ResponseWriter, r *http.Request, a service.Accounts, p *service.Principal) {
		var req struct {
			UserIDs []string `json:"userIds"`
		}
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		result, status := chats.AddContactChatMembers(r.Context(), state.Chats(a.DB, a.Demo, a.Config.FirebaseEnabled(), p.User), r.PathValue("chatId"), req.UserIDs)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, 200, result)
	}))
}
