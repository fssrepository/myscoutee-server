package controller

import (
	"encoding/json"
	"net/http"
	"strings"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	admin "github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	community "github.com/fssrepository/myscoutee-server/go/domain/community/service"
	"github.com/fssrepository/myscoutee-server/go/domain/feedback/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

func Register(mux *http.ServeMux, a *auth.Auth, client redis.Client) {
	mux.HandleFunc("POST /feedback/submit", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		submit(w, r, accounts, p, client)
	}))
	mux.HandleFunc("GET /feedback", a.Require(states))
	mux.HandleFunc("POST /feedback/page", a.Require(page))
	mux.HandleFunc("GET /feedback/evaluations/stats/{provider}", a.Require(evaluation))
	mux.HandleFunc("POST /feedback/evaluations/{id}", a.Require(evaluation))
	mux.HandleFunc("POST /feedback/detail", a.Require(detail))
	mux.HandleFunc("POST /feedback/stat", a.Require(detail))
	mux.HandleFunc("GET /feedback/received", a.Require(states))
	for _, action := range []string{"note", "remove", "restore"} {
		mux.HandleFunc("POST /feedback/"+action, a.Require(change))
	}
}

func states(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	if !r.URL.Query().Has("userId") {
		w.WriteHeader(400)
		return
	}
	user, _ := p.User["userId"].(string)
	if user == "" {
		w.WriteHeader(401)
		return
	}
	query := service.QueryStates
	if r.URL.Path == "/feedback/received" {
		query = service.Received
	}
	result, err := query(r.Context(), a.DB, user)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func change(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var req struct {
		UserID  string
		EventID string
		Text    string
	}
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	actor, _ := p.User["userId"].(string)
	if actor == "" {
		w.WriteHeader(401)
		return
	}
	if requested := strings.TrimSpace(req.UserID); requested != "" && requested != actor {
		w.WriteHeader(403)
		return
	}
	w.WriteHeader(service.ChangeState(r.Context(), a.DB, p.User, strings.TrimPrefix(r.URL.Path, "/feedback/"), strings.TrimSpace(req.EventID), strings.TrimSpace(req.Text)))
}
func detail(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var req struct{ EventID string }
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	query := service.Detail
	if r.URL.Path == "/feedback/stat" {
		query = service.Stat
	}
	result, err := query(r.Context(), a.DB, p.User, strings.TrimSpace(req.EventID))
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}
func submit(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, client redis.Client) {
	var req service.FeedbackSubmission
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	result, status := service.Submit(r.Context(), a.DB, p.User, req, a.Roles().Outbox)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	actor, _ := p.User["userId"].(string)
	telemetry.Record(r.Context(), client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: "feedback.submitted", Domain: "events", EntityID: strings.TrimSpace(req.Feedback.EventID), ActorUserID: actor})
	bootstrap.JSON(w, 200, result)
}
func evaluation(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var cmd service.EvaluationCommand
	if r.Method == "POST" {
		if json.NewDecoder(r.Body).Decode(&cmd) != nil {
			w.WriteHeader(400)
			return
		}
	} else if !r.URL.Query().Has("userId") {
		w.WriteHeader(400)
		return
	}
	actor, status := community.Actor(r.Context(), a.DB, p.User)
	if status != 0 {
		w.WriteHeader(status)
		return
	}
	if r.Method == "POST" {
		outbox := a.Roles().Outbox
		outbox.Group = groups.BaseIDs[1]
		w.WriteHeader(service.EvaluationAction(r.Context(), a.DB, actor, r.PathValue("id"), cmd, outbox))
		return
	}
	result, err := service.EvaluationStats(r.Context(), a.DB, r.PathValue("provider"))
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}
func page(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var q service.PageQuery
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	result, status := service.Page(r.Context(), a.DB, p.User, q)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}
