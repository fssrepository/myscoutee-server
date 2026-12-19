package controller

import (
	"cmp"
	"context"
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	admin "github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	conversations "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
	moderation "github.com/fssrepository/myscoutee-server/go/domain/content/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"math"
	"net/http"
	"strconv"
	"strings"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/assets/service"
)

func LifecycleWork(outbox jobs.Outbox) service.AssetLifecycleWork {
	return service.AssetLifecycleWork{Outbox: outbox, Project: conversations.ProjectAttachment, Refresh: profiles.RefreshAssetCounters, Moderate: func(ctx context.Context, db *mongo.Database, row bson.M) int {
		return moderation.RegisterAsset(ctx, db, row, profiles.RefreshAssetCounters)
	}}
}

func Register(mux *http.ServeMux, a *auth.Auth, client redis.Client) {
	mux.HandleFunc("POST /assets/members/action", a.Require(assetMemberAction(client)))
	mux.HandleFunc("POST /assets/upsert", a.Require(saveAsset(client, false)))
	mux.HandleFunc("POST /assets/requests", a.Require(saveAsset(client, true)))
	mux.HandleFunc("POST /assets/replace", a.Require(replaceAssets(client)))
	mux.HandleFunc("POST /assets/delete", a.Require(changeStatus(client, trash)))
	mux.HandleFunc("POST /assets/leave-ownership", a.Require(changeStatus(client, leaveOwnership)))
	mux.HandleFunc("POST /assets/take-over", a.Require(changeStatus(client, takeOver)))
	mux.HandleFunc("POST /assets/restore", a.Require(changeStatus(client, restore)))
	mux.HandleFunc("GET /assets", a.Require(queryAssets))
	mux.HandleFunc("POST /assets/make-manager", a.Require(changeManager(false)))
	mux.HandleFunc("POST /assets/revoke-manager", a.Require(changeManager(true)))
	mux.HandleFunc("GET /assets/explore", a.Require(exploreAssets))
	mux.HandleFunc("GET /assets/{assetId}/availability", a.Require(availability(false)))
	mux.HandleFunc("GET /assets/{assetId}/availability/stats", a.Require(availability(true)))
	mux.HandleFunc("GET /assets/{assetId}", a.Require(assetDetail))
	mux.HandleFunc("GET /assets/tickets", a.Require(tickets))
	mux.HandleFunc("POST /assets/tickets/sync", a.Require(tickets))
	mux.HandleFunc("POST /assets/tickets/validate", a.Require(validateTicket))
}

func tickets(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	request := dto.TicketSync{Order: q.Get("order")}
	page, size := 0, 20
	if r.Method == "POST" {
		if json.NewDecoder(r.Body).Decode(&request) != nil {
			w.WriteHeader(400)
			return
		}
	} else {
		var err, errorSize error
		page, err = strconv.Atoi(cmp.Or(q.Get("page"), "0"))
		size, errorSize = strconv.Atoi(cmp.Or(q.Get("pageSize"), "20"))
		if err != nil || errorSize != nil {
			w.WriteHeader(400)
			return
		}
	}
	if r.Method == "POST" {
		size = math.MaxInt
	}
	rows, total, err := service.QueryTickets(r.Context(), a.DB, p.UserID, request.Order, page, size)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if r.Method == "POST" {
		bootstrap.JSON(w, 200, service.SyncTickets(rows, request))
		return
	}
	bootstrap.JSON(w, 200, map[string]any{"items": rows, "total": total})
}

func validateTicket(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var request dto.TicketValidation
	if json.NewDecoder(r.Body).Decode(&request) != nil {
		w.WriteHeader(400)
		return
	}
	result, err := service.ValidateTicket(r.Context(), a.DB, p.User, request.Code, a.Roles().Outbox)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func changeManager(revoke bool) func(http.ResponseWriter, *http.Request, account.Accounts, *account.Principal) {
	return func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		var q *dto.AssetMakeManagerRequest
		if json.NewDecoder(r.Body).Decode(&q) != nil || q == nil {
			w.WriteHeader(400)
			return
		}
		card, status := service.ChangeAssetManager(r.Context(), a.DB, p.User, *q, revoke, a.Roles().Outbox)
		if card == nil {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, status, card)
	}
}

func pageParams(r *http.Request) (*int, *int, bool) {
	params := r.URL.Query()
	parse := func(key string) (*int, error) {
		raw := params.Get(key)
		if raw == "" {
			return nil, nil
		}
		v, err := strconv.ParseInt(strings.TrimSpace(raw), 10, 32)
		return new(int(v)), err
	}
	page, e1 := parse("page")
	size, e2 := parse("pageSize")
	return page, size, e1 == nil && e2 == nil
}

func availability(stats bool) func(http.ResponseWriter, *http.Request, account.Accounts, *account.Principal) {
	return func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		page, size, ok := pageParams(r)
		if !ok {
			w.WriteHeader(400)
			return
		}
		params := r.URL.Query()
		q := dto.AssetAvailabilityQuery{DateISO: params.Get("dateIso"), RangeStart: params.Get("rangeStart"), RangeEnd: params.Get("rangeEnd"), Filter: params.Get("filter"), Order: params.Get("order"), Page: page, PageSize: size, Cursor: params.Get("cursor")}
		asset := strings.TrimSpace(r.PathValue("assetId"))
		owner := p.UserID
		if p.Identity != nil && p.Identity.UserID == p.UserID && p.Identity.AccountUserID != "" {
			owner = p.Identity.AccountUserID
		} else if linked := service.AssetAccount(p.User); linked != "" {
			owner = linked
		}
		var result any
		var err error
		if stats {
			result, err = service.LoadOccupancyStats(r.Context(), a.DB, owner, asset, q)
		} else {
			result, err = service.LoadOccupancy(r.Context(), a.DB, owner, asset, q)
		}
		if err != nil {
			w.WriteHeader(503)
			return
		}
		bootstrap.JSON(w, 200, result)
	}
}

func exploreAssets(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	params := r.URL.Query()
	if !params.Has("type") {
		w.WriteHeader(400)
		return
	}
	q := dto.AssetExploreQuery{Type: params.Get("type"), Category: params.Get("category"), StartAtISO: params.Get("startAtIso"), EndAtISO: params.Get("endAtIso"), Order: params.Get("order"), Cursor: params.Get("cursor")}
	var ok bool
	q.Page, q.PageSize, ok = pageParams(r)
	if !ok {
		w.WriteHeader(400)
		return
	}
	var result any
	var err error
	if q.Page != nil || q.PageSize != nil || strings.TrimSpace(q.Cursor) != "" || strings.TrimSpace(q.Order) != "" || strings.TrimSpace(q.StartAtISO) != "" || strings.TrimSpace(q.EndAtISO) != "" {
		result, err = service.QueryVisibleAssetsPage(r.Context(), a.DB, p.User, q)
	} else {
		result, err = service.QueryVisibleAssets(r.Context(), a.DB, p.User, q)
	}
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func queryAssets(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	rows, err := service.QueryAssets(r.Context(), a.DB, p.User)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, rows)
}
func assetDetail(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	card, err := service.AssetDetail(r.Context(), a.DB, p.User, strings.TrimSpace(r.PathValue("assetId")), strings.TrimSpace(q.Get("eventId")), strings.TrimSpace(q.Get("subEventId")))
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if card == nil {
		w.WriteHeader(200)
		return
	}
	bootstrap.JSON(w, 200, card)
}

type assetAction int

const (
	trash assetAction = iota
	restore
	leaveOwnership
	takeOver
)

func changeStatus(client redis.Client, action assetAction) func(http.ResponseWriter, *http.Request, account.Accounts, *account.Principal) {
	return func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		var q *dto.AssetDeleteRequest
		if json.NewDecoder(r.Body).Decode(&q) != nil || q == nil {
			w.WriteHeader(400)
			return
		}
		work := LifecycleWork(a.Roles().Outbox)
		var card *dto.Asset
		var status int
		var changed bool
		var key string
		switch action {
		case leaveOwnership:
			card, status = work.LeaveOwnership(r.Context(), p.User, *q)
			changed, key = card != nil, "asset.owner.left"
		case takeOver:
			card, status = work.TakeOver(r.Context(), p.User, *q)
		case trash, restore:
			card, changed, status = work.ChangeStatus(r.Context(), p.User, *q, action == restore)
			key = "asset.trashed"
			if action == restore {
				key = "asset.restored"
			}
		}
		if changed {
			telemetry.Record(r.Context(), client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: key, Domain: "assets", EntityID: strings.TrimSpace(q.AssetID), ActorUserID: service.AssetAccount(p.User)})
		}
		if card == nil {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, status, card)
	}
}

func replaceAssets(client redis.Client) func(http.ResponseWriter, *http.Request, account.Accounts, *account.Principal) {
	return func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		var q *dto.AssetReplaceRequest
		if json.NewDecoder(r.Body).Decode(&q) != nil || q == nil {
			w.WriteHeader(400)
			return
		}
		ids, status := LifecycleWork(a.Roles().Outbox).Replace(r.Context(), p.User, *q)
		for _, id := range ids {
			telemetry.Record(r.Context(), client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: "asset.trashed", Domain: "assets", EntityID: id, ActorUserID: service.AssetAccount(p.User)})
		}
		w.WriteHeader(status)
	}
}

func saveAsset(client redis.Client, requestsOnly bool) func(http.ResponseWriter, *http.Request, account.Accounts, *account.Principal) {
	return func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		work := LifecycleWork(a.Roles().Outbox)
		var card *dto.Asset
		var status int
		if requestsOnly {
			var q dto.AssetRequestsSaveRequest
			if json.NewDecoder(r.Body).Decode(&q) != nil {
				w.WriteHeader(400)
				return
			}
			card, status = work.SaveRequests(r.Context(), p.User, q)
		} else {
			var q dto.AssetUpsertRequest
			if json.NewDecoder(r.Body).Decode(&q) != nil {
				w.WriteHeader(400)
				return
			}
			card, status = work.Upsert(r.Context(), p.User, q)
		}
		if card == nil {
			w.WriteHeader(status)
			return
		}
		if card.OwnerUserID != nil {
			telemetry.Record(r.Context(), client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: "asset.saved", Domain: "assets", EntityID: card.ID, ActorUserID: *card.OwnerUserID})
		}
		bootstrap.JSON(w, status, card)
	}
}

func assetMemberAction(client redis.Client) func(http.ResponseWriter, *http.Request, account.Accounts, *account.Principal) {
	return func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		var q dto.AssetMemberStatusChangeRequest
		if json.NewDecoder(r.Body).Decode(&q) != nil {
			w.WriteHeader(400)
			return
		}
		result, key, status := LifecycleWork(a.Roles().Outbox).MemberAction(r.Context(), p.User, q)
		if result == nil {
			w.WriteHeader(status)
			return
		}
		if key != "" {
			telemetry.Record(r.Context(), client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: key, Domain: "assets", EntityID: result.AssetID, ActorUserID: result.UserID})
		}
		bootstrap.JSON(w, status, result)
	}
}
