package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/community/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"net/http"
	"strconv"
)

func registerAnnouncements(mux *http.ServeMux, a *auth.Auth) {
	mux.HandleFunc("POST /community-announcements", a.Require(writeAnnouncement))
	mux.HandleFunc("POST /community-announcements/{id}/action", a.Require(writeAnnouncement))
	mux.HandleFunc("GET /community-announcements", a.Require(readAnnouncements))
	mux.HandleFunc("GET /community-announcements/{id}", a.Require(readAnnouncements))
}

func readAnnouncements(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	if !q.Has("userId") {
		w.WriteHeader(400)
		return
	}
	actor, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	var value bson.M
	if id := r.PathValue("id"); id != "" {
		value, status = service.AnnouncementDetail(r.Context(), a.DB, actor, id)
	} else {
		if !q.Has("communityId") {
			w.WriteHeader(400)
			return
		}
		query := service.AnnouncementQuery{Group: q.Get("communityId"), Status: q.Get("status"), Cursor: q.Get("cursor"), Size: 20}
		if raw := q.Get("pageSize"); raw != "" {
			size, err := strconv.ParseInt(raw, 10, 32)
			if err != nil {
				w.WriteHeader(400)
				return
			}
			query.Size = int(size)
		}
		voting, ok := service.VotingFilter(q.Get("voting"))
		if !ok {
			w.WriteHeader(400)
			return
		}
		query.Voting = voting
		value, status = service.AnnouncementsPage(r.Context(), a.DB, actor, query)
	}
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, value)
}

func writeAnnouncement(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	actor, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	outbox := a.Roles().Outbox
	outbox.Group = groups.BaseIDs[1]
	var value bson.M
	if id := r.PathValue("id"); id != "" {
		var cmd service.AnnouncementCommand
		if json.NewDecoder(r.Body).Decode(&cmd) != nil {
			w.WriteHeader(400)
			return
		}
		value, status = service.AnnouncementAction(r.Context(), a.DB, actor, id, cmd, outbox)
	} else {
		var req service.SaveAnnouncementRequest
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		profile, _ := p.User["userId"].(string)
		value, status = service.SaveAnnouncement(r.Context(), a.DB, actor, profile, req, outbox)
	}
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, value)
}
