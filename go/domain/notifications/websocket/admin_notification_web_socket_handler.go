package websocket

import (
	"context"
	"net/http"
	"time"

	"github.com/coder/websocket"

	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/websocket"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
)

func Register(parent context.Context, mux *http.ServeMux, authn *auth.Auth, registries []*jobs.NotificationRuleRegistry) {
	mux.HandleFunc("GET /admin/notifications/ws", authn.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		if _, ok := chat.Handshake(r); !ok {
			w.WriteHeader(400)
			return
		}
		actor, status := admin.ResolveAdmin(r.Context(), a, p, r.URL.Query().Get("adminUserId"))
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		for _, registry := range registries {
			if registry.DB != a.DB {
				continue
			}
			conn, err := websocket.Accept(w, r, &websocket.AcceptOptions{OriginPatterns: chat.Origins()})
			if err != nil {
				return
			}
			defer conn.CloseNow()
			ctx := conn.CloseRead(parent)
			stream, unsubscribe := registry.Subscribe(actor.Group)
			defer unsubscribe()
			for {
				select {
				case <-ctx.Done():
					return
				case data, ok := <-stream:
					if !ok {
						return
					}
					write, stop := context.WithTimeout(ctx, 10*time.Second)
					err := conn.Write(write, websocket.MessageText, data)
					stop()
					if err != nil {
						return
					}
				}
			}
		}
		w.WriteHeader(403)
	}))
}
