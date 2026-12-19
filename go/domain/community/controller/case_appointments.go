package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	"github.com/fssrepository/myscoutee-server/go/domain/community/service"
	"net/http"
	"strconv"
)

func appointmentSlots(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	if !q.Has("userId") || !q.Has("serviceId") || !q.Has("providerAccountId") {
		w.WriteHeader(400)
		return
	}
	query := service.AppointmentQuery{ServiceID: q.Get("serviceId"), Provider: q.Get("providerAccountId"), View: q.Get("view"), Cursor: q.Get("cursor"), Limit: 20}
	if q.Has("rangeStart") {
		v := q.Get("rangeStart")
		query.Start = &v
	}
	if q.Has("rangeEnd") {
		v := q.Get("rangeEnd")
		query.End = &v
	}
	if s := q.Get("limit"); s != "" {
		n, err := strconv.ParseInt(s, 10, 32)
		if err != nil {
			w.WriteHeader(400)
			return
		}
		query.Limit = int(n)
	}
	actor, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	value, status := service.AppointmentSlots(r.Context(), a.DB, actor, r.PathValue("id"), query)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, value)
}

func changeAppointments(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, state chat.ChatState) {
	actor, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	var change *service.CaseChange
	var value any
	caseID := r.PathValue("id")
	if id := r.PathValue("appointment"); id != "" {
		var req struct{ ProviderAccountID *string }
		if json.NewDecoder(r.Body).Decode(&req) != nil || req.ProviderAccountID == nil {
			w.WriteHeader(400)
			return
		}
		change, status = service.CancelAppointment(r.Context(), a.DB, actor, caseID, *req.ProviderAccountID, id)
	} else {
		var req service.AppointmentSelection
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		value, change, status = service.SaveAppointments(r.Context(), a.DB, actor, caseID, req)
	}
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	if !PublishCase(r, a, p.User, state, actor, change) {
		w.WriteHeader(503)
		return
	}
	if value == nil {
		w.WriteHeader(200)
		return
	}
	bootstrap.JSON(w, 200, value)
}

func providerCalendar(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	if !q.Has("userId") || !q.Has("rangeStart") || !q.Has("rangeEnd") {
		w.WriteHeader(400)
		return
	}
	actor, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	rows, status := service.ProviderAgenda(r.Context(), a.DB, actor, q.Get("rangeStart"), q.Get("rangeEnd"))
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, rows)
}
