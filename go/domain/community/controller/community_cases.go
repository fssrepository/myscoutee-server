package controller

import (
	"encoding/json"
	"go.mongodb.org/mongo-driver/v2/bson"
	"net/http"
	"strconv"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	conversations "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
	"github.com/fssrepository/myscoutee-server/go/domain/community/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/community/service"
	scheduled "github.com/fssrepository/myscoutee-server/go/domain/email/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

func Register(mux *http.ServeMux, a *auth.Auth, state chat.ChatState) {
	registerOfferings(mux, a)
	registerAnnouncements(mux, a)
	mux.HandleFunc("GET /operator/community/providers", a.RequireOperator(providers))
	mux.HandleFunc("GET /service-offerings/calendar", a.Require(providerCalendar))
	writeAppointments := a.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		changeAppointments(w, r, a, p, state)
	})
	mux.HandleFunc("POST /community-cases/{id}/appointments", writeAppointments)
	mux.HandleFunc("POST /community-cases/{id}/appointments/{appointment}/cancel", writeAppointments)
	mux.HandleFunc("GET /community-cases/{id}/appointments", a.Require(appointmentSlots))
	mux.HandleFunc("POST /community-cases", a.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		saveCase(w, r, a, p, state)
	}))
	mux.HandleFunc("POST /community-cases/{id}/action", a.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		caseAction(w, r, a, p, state)
	}))
	mux.HandleFunc("GET /community-cases/tasks", a.Require(caseRequest))
	mux.HandleFunc("POST /community-cases/tasks", a.Require(taskMutation))
	mux.HandleFunc("POST /community-cases/tasks/{id}/action", a.Require(taskMutation))
	mux.HandleFunc("GET /community-cases", a.Require(caseRequest))
	mux.HandleFunc("GET /community-cases/{id}", a.Require(caseRequest))
	mux.HandleFunc("POST /community-cases/{id}/read", a.Require(caseRequest))
}
func caseRequest(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	read := r.Method == http.MethodPost
	if read {
		var req *struct {
			UserID  string
			Version *int64
		}
		if json.NewDecoder(r.Body).Decode(&req) != nil || req == nil {
			w.WriteHeader(400)
			return
		}
	} else if !q.Has("userId") {
		w.WriteHeader(400)
		return
	}
	actor, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	if id := r.PathValue("id"); id != "" {
		item, status := service.CaseDetail(r.Context(), a.DB, actor, id, read)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, 200, item)
		return
	}
	query := service.CaseQuery{Status: q.Get("status"), CaseType: q.Get("caseType"), Cursor: q.Get("cursor"), PageSize: 20}
	if size := q.Get("pageSize"); size != "" {
		n, e := strconv.ParseInt(size, 10, 32)
		if e != nil {
			w.WriteHeader(400)
			return
		}
		query.PageSize = int(n)
	}
	if q.Has("rangeStart") {
		v := q.Get("rangeStart")
		query.RangeStart = &v
	}
	if q.Has("rangeEnd") {
		v := q.Get("rangeEnd")
		query.RangeEnd = &v
	}
	var page bson.M
	if r.URL.Path == "/community-cases/tasks" {
		if query.Status == "" {
			query.Status = "active"
		}
		page, status = service.TasksPage(r.Context(), a.DB, actor, query.Status, query.Cursor, query.PageSize)
	} else {
		page, status = service.CasesPage(r.Context(), a.DB, actor, query)
	}
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, page)
}

func saveCase(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, state chat.ChatState) {
	var q service.SaveCaseRequest
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	actor, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	change, status := service.SaveCase(r.Context(), a.DB, actor, q)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	finishCase(w, r, a, p, state, actor, change)
}
func caseAction(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, state chat.ChatState) {
	var cmd dto.CaseCommand
	if json.NewDecoder(r.Body).Decode(&cmd) != nil {
		w.WriteHeader(400)
		return
	}
	actor, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	change, status := service.CaseAction(r.Context(), a.DB, actor, r.PathValue("id"), cmd)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	finishCase(w, r, a, p, state, actor, change)
}
func finishCase(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, state chat.ChatState, actor string, change *service.CaseChange) {
	ctx := r.Context()
	if !PublishCase(r, a, p.User, state, actor, change) {
		w.WriteHeader(503)
		return
	}
	item, status := change.Item(ctx, a.DB, actor)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, item)
}

func taskMutation(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	actor, status := service.Actor(r.Context(), a.DB, p.User)
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	var item bson.M
	if id := r.PathValue("id"); id != "" {
		var cmd struct {
			Action  string
			Version *int64
		}
		if json.NewDecoder(r.Body).Decode(&cmd) != nil {
			w.WriteHeader(400)
			return
		}
		item, status = service.TaskAction(r.Context(), a.DB, actor, id, cmd.Action)
	} else {
		var req service.SaveTaskRequest
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		item, status = service.SaveTask(r.Context(), a.DB, actor, req)
	}
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, item)
}

func PublishCase(r *http.Request, a account.Accounts, profile bson.M, state chat.ChatState, actor string, change *service.CaseChange) bool {
	ctx := r.Context()
	if change.Action == "complete" {
		key, snapshot, err := change.Snapshot()
		if err != nil || scheduled.ScheduleCaseFeedback(ctx, a.DB, groups.BaseIDs[1], key, snapshot) != nil {
			return false
		}
	}
	if change.Action != "" {
		c := state.Chats(a.DB, a.Demo, a.Config.FirebaseEnabled(), profile)
		outbox := a.Roles().Outbox
		outbox.Group = groups.BaseIDs[1]
		if conversations.SyncCaseChat(ctx, c, change.Conversation.ID, &change.Conversation) != nil || change.Notify(ctx, a.DB, actor, outbox) != nil {
			return false
		}
	}
	return true
}
