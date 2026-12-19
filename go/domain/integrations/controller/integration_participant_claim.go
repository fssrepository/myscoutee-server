package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	admin "github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"github.com/fssrepository/myscoutee-server/go/domain/integrations/service"
	"net/http"
)

func RegisterParticipantInvites(mux *http.ServeMux, a *auth.Auth, client redis.Client) {
	mux.HandleFunc("POST /auth/me/partner-invite/link", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		w.Header().Set("Cache-Control", "no-store")
		var request struct {
			Kind string `json:"ownerType"`
			ID   string `json:"entityId"`
		}
		if json.NewDecoder(r.Body).Decode(&request) != nil {
			w.WriteHeader(400)
			return
		}
		result, status := service.ExternalLink(r.Context(), accounts.DB, p.User, request.Kind, request.ID)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, 200, result)
	}))
	mux.HandleFunc("POST /auth/me/partner-invite/claim", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		w.Header().Set("Cache-Control", "no-store")
		var request struct {
			Token string `json:"token"`
		}
		if json.NewDecoder(r.Body).Decode(&request) != nil {
			w.WriteHeader(400)
			return
		}
		ctx := r.Context()
		result, code := service.ClaimParticipant(ctx, accounts.DB, p.User, request.Token, accounts.Roles().Outbox)
		if code != 200 {
			w.WriteHeader(code)
			return
		}
		id, _ := result.Response["eventId"].(string)
		if result.ChangedUser != "" {
			event := admin.AdminTelemetryEvent{EventKey: "event.member.joined", Domain: "events", EntityID: id, ActorUserID: result.ChangedUser}
			if result.InvitedBy != "" {
				amount := int64(1)
				event.EventKey, event.ActorUserID, event.Amount = "event.member.invited", result.InvitedBy, &amount
			} else if affinity.EventMembersChanged(ctx, accounts.DB, id, result.ChangedUser) != nil {
				w.WriteHeader(503)
				return
			}
			telemetry.Record(ctx, client, accounts.Demo, nil, event)
			if profiles.RefreshEventCounters(ctx, accounts.DB, []string{result.ChangedUser}) != nil {
				w.WriteHeader(503)
				return
			}
		}
		bootstrap.JSON(w, 200, result.Response)
	}))
}
