package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"net/http"
	"strconv"
	"strings"
)

func mingleResponse(w http.ResponseWriter, state *dto.MingleState, err *service.MingleError) {
	if err != nil {
		bootstrap.JSON(w, err.Status, err)
		return
	}
	if state == nil {
		w.WriteHeader(200)
		return
	}
	bootstrap.JSON(w, 200, state)
}
func mingleState(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	if !q.Has("userId") {
		w.WriteHeader(400)
		return
	}
	var round int
	if raw := q.Get("roundNumber"); raw != "" {
		n, e := strconv.ParseInt(raw, 10, 32)
		if e != nil {
			w.WriteHeader(400)
			return
		}
		round = int(n)
	}
	state, err := service.QueryMingle(r.Context(), a.DB, p.User, strings.TrimSpace(q.Get("eventId")), round)
	mingleResponse(w, state, err)
}

func mingleAction(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var q dto.MingleActionRequest
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	state, err := Scheduler().ApplyMingle(r.Context(), a.DB, p.User, a.Roles().Outbox, q)
	mingleResponse(w, state, err)
}
