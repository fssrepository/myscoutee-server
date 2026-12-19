package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
	"net/http"
	"strings"
)

func inviteCandidates(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var q dto.InviteCandidatesRequest
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	user := p.User
	kind, id := strings.TrimSpace(q.OwnerType), strings.TrimSpace(q.OwnerID)
	accountID, _ := user["accountUserId"].(string)
	if q.Purpose != "payment" && id != "" && (kind == "community" || kind == "asset" && id == accountID) {
		actor, status := groups.Actor(r.Context(), a.DB, user)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		if kind == "community" {
			if status := groups.RequireAdmin(r.Context(), a.DB, actor, id); status != 200 {
				w.WriteHeader(status)
				return
			}
		}
		user = actor
	}
	result, err := service.InviteCandidates(r.Context(), a.DB, user, q, profiles.GameCard)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}
