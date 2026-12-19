package controller

import (
	"encoding/json"
	"net/http"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	"github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	"github.com/fssrepository/myscoutee-server/go/domain/chat/dto"
	conversations "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
)

func RegisterResourceConversations(mux *http.ServeMux, auth *auth.Auth, state chat.ChatState) {
	mux.HandleFunc("POST /activities/chats/service", auth.Require(func(w http.ResponseWriter, r *http.Request, a service.Accounts, p *service.Principal) {
		var req dto.ServiceRequest
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		result, status := conversations.EnsureServiceChat(r.Context(), state.Chats(a.DB, a.Demo, a.Config.FirebaseEnabled(), p.User), req)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, 200, result)
	}))
}
