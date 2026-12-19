package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	"net/http"
)

func following(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	uid, _ := p.User["userId"].(string)
	if uid == "" {
		w.WriteHeader(401)
		return
	}
	if r.Method == "GET" {
		if !r.URL.Query().Has("userId") {
			w.WriteHeader(400)
			return
		}
		rows, err := service.FollowedMembers(r.Context(), a.DB, p.User)
		if err != nil {
			w.WriteHeader(503)
			return
		}
		bootstrap.JSON(w, 200, rows)
		return
	}
	var q struct {
		OrganizerID string `json:"organizerId"`
		Followed    bool   `json:"followed"`
	}
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	row, status := service.ChangeFollowing(r.Context(), a.DB, uid, q.OrganizerID, q.Followed)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, row)
}
