package controller

import (
	"encoding/json"
	"net/http"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	"github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	support "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
)

func RegisterSupport(mux *http.ServeMux, auth *auth.Auth, state chat.ChatState) {
	mux.HandleFunc("POST /activities/chats/{chatId}/support-case", auth.Require(func(w http.ResponseWriter, r *http.Request, a service.Accounts, p *service.Principal) {
		var req struct {
			UserID *string `json:"userId"`
			Action string  `json:"action"`
		}
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		subject := r.URL.Query().Get("userId")
		if req.UserID != nil {
			subject = *req.UserID
		}
		result, status := support.UpdateSupportCase(r.Context(), state.Chats(a.DB, a.Demo, a.Config.FirebaseEnabled(), p.User), r.PathValue("chatId"), subject, req.Action)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, 200, result)
	}))
}
