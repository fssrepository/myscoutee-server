package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	admin "github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/affinity/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"net/http"
)

func syncRates(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, client redis.Client) {
	actor, _ := p.User["userId"].(string)
	if actor == "" {
		w.WriteHeader(401)
		return
	}
	var req dto.UserRatesSyncRequest
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	res, count, err := service.SyncRates(r.Context(), a.Roles().Outbox, p.User, req, profiles.RefreshForViewers)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if count > 0 {
		telemetry.Record(r.Context(), client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: "rates.synced", Domain: "matching", ActorUserID: actor, Amount: &count})
	}
	bootstrap.JSON(w, 200, res)
}
