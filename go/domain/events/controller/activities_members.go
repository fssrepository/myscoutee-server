package controller

import (
	"context"
	"encoding/json"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	conversations "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"net/http"
	"strconv"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	admin "github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
)

const path = "/activities/events/members"

func RegisterMembers(mux *http.ServeMux, a *auth.Auth, client redis.Client, state chat.ChatState, owner payments.CancellationPayments) {
	mux.HandleFunc("POST /activities/events/invite-candidates", a.Require(inviteCandidates))
	mux.HandleFunc("POST "+path+"/replace", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		replaceMembers(w, r, accounts, p, state, owner)
	}))
	handler := func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		members(w, r, accounts, p, client, state, owner)
	}
	mux.HandleFunc("GET "+path, a.Require(handler))
	mux.HandleFunc("POST "+path+"/sync", a.Require(handler))
	mux.HandleFunc("POST "+path+"/invite", a.Require(handler))
	mux.HandleFunc("POST "+path+"/action", a.Require(handler))
	mux.HandleFunc("POST "+path+"/summaries", a.Require(summaries))
}

func summaries(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var req dto.SummariesRequest
	if json.NewDecoder(r.Body).Decode(&req) != nil || req.Owners == nil {
		w.WriteHeader(400)
		return
	}
	var actor bson.M
	var status int
	result := []bson.M{}
	for _, o := range req.Owners {
		var row bson.M
		if o.Kind == "community" {
			if actor == nil {
				actor, status = groups.Actor(r.Context(), a.DB, p.User)
				if status != 200 {
					w.WriteHeader(status)
					return
				}
			}
			row, status = groups.MemberSummary(r.Context(), a.DB, actor, o.ID)
		} else {
			row, status = service.MemberSummary(r.Context(), a.DB, p.User, o)
		}
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		if row != nil {
			result = append(result, row)
		}
	}
	bootstrap.JSON(w, 200, result)
}

func members(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, client redis.Client, state chat.ChatState, owner payments.CancellationPayments) {
	var req dto.MembersRequest
	pending := false
	if r.Method == "GET" {
		q := r.URL.Query()
		if !q.Has("ownerType") || !q.Has("ownerId") {
			w.WriteHeader(400)
			return
		}
		req.EventID, req.SubEventID, req.AssetRequestID = q.Get("eventId"), q.Get("subEventId"), q.Get("assetRequestId")
		req.Owner = dto.MemberOwner{Kind: q.Get("ownerType"), ID: q.Get("ownerId")}
		if v := q.Get("pendingOnly"); v != "" {
			var err error
			pending, err = strconv.ParseBool(v)
			if err != nil {
				w.WriteHeader(400)
				return
			}
		}
	} else if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	if r.URL.Path == path+"/invite" && strings.TrimSpace(req.Owner.Kind) == "event" {
		ctx := r.Context()
		id := strings.TrimSpace(req.Owner.ID)
		result, status := service.InviteEventMembers(ctx, a.DB, p.User, id, req.UserIDs)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		if len(result.Invited) > 0 {
			uid, _ := p.User["userId"].(string)
			amount := int64(len(result.Invited))
			telemetry.Record(ctx, client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: "event.member.invited", Domain: "events", EntityID: id, ActorUserID: uid, Amount: &amount})
			if profiles.RefreshEventCounters(ctx, a.DB, result.Invited) != nil || service.NotifyInvitees(ctx, a.Roles().Outbox, result.Event, result.Invited, uid) != nil {
				w.WriteHeader(503)
				return
			}
		}
		rows, status := service.ActivityRoster(ctx, a.DB, p.User, dto.MembersRequest{Owner: req.Owner}, false, false, profiles.GameCard)
		if status == 403 {
			rows = []bson.M{}
		} else if status != 200 {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, 200, bson.M{"members": rows, "invitedUserIds": result.Invited, "rejections": result.Rejections, "group": nil})
		return
	}
	if r.URL.Path == path+"/action" && strings.TrimSpace(req.Owner.Kind) == "event" {
		eventAction(w, r, a, p, client, state, req, owner)
		return
	}
	if r.URL.Path == path+"/action" && (req.Owner.Kind == "asset" || req.Owner.Kind == "subEvent" || req.Owner.Kind == "group") {
		ctx := r.Context()
		key, code := service.ApplyManagedAction(ctx, a.DB, p.User, req, func(m *service.ManagedMemberAction, next bson.M) int {
			if m.Scoped {
				change, code := assets.ApplyScopedMember(ctx, a.DB, m, next)
				if code != 200 || change == nil {
					return code
				}
				if change.Notify(ctx, a.DB, m.Event, m.Stage, m.Actor, a.Roles().Outbox) != nil {
					return 503
				}
				owner, _ := change.After["ownerUserId"].(string)
				recordAssetRequests(ctx, client, a.Demo, m.ID, owner)
			} else if assets.SyncRequestsFromMembers(ctx, a.DB, m.Asset, []bson.M{next}) != nil {
				return 503
			}
			return 200
		})
		if code != 200 {
			w.WriteHeader(code)
			return
		}
		actor, _ := p.User["userId"].(string)
		if key != "" {
			amount := int64(1)
			telemetry.Record(ctx, client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: key, Domain: req.Owner.Kind, EntityID: req.Owner.ID, ActorUserID: actor, Amount: &amount, Tags: map[string]string{"targetUserId": req.TargetUserID}})
		}
		actionResponse(w, r, a, p, req, actor)
		return
	}
	if req.Owner.Kind != "community" && (r.URL.Path == path || r.URL.Path == path+"/sync") {
		rows, status := service.ActivityRoster(r.Context(), a.DB, p.User, req, pending, r.Method == "POST", profiles.GameCard)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		if r.Method == "POST" {
			known := []dto.KnownMember{}
			seen := map[string]int{}
			for _, v := range req.Known {
				v.ID = strings.TrimSpace(v.ID)
				v.Revision = strings.TrimSpace(v.Revision)
				if v.ID == "" {
					continue
				}
				if i, ok := seen[v.ID]; ok {
					known[i] = v
				} else {
					seen[v.ID] = len(known)
					known = append(known, v)
				}
			}
			bootstrap.JSON(w, 200, service.SyncRoster(rows, known))
		} else {
			bootstrap.JSON(w, 200, rows)
		}
		return
	}
	if req.Owner.Kind != "community" || req.Owner.ID == "" {
		w.WriteHeader(400)
		return
	}
	actor, status := groups.Actor(r.Context(), a.DB, p.User)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	if r.URL.Path == path+"/action" {
		result, status := groups.MemberAction(r.Context(), a.DB, actor, req.Owner.ID, req.TargetUserID, req.Action, a.Roles().Outbox)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, 200, result)
		return
	}
	if r.URL.Path == path+"/invite" {
		result, status := groups.Invite(r.Context(), a.DB, actor, req.Owner.ID, req.UserIDs, a.Roles().Outbox)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, 200, result)
		return
	}
	rows, status := groups.Roster(r.Context(), a.DB, actor, req.Owner.ID, pending)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	if r.Method == "POST" {
		bootstrap.JSON(w, 200, service.SyncRoster(rows, req.Known))
		return
	}
	bootstrap.JSON(w, 200, rows)
}

func eventAction(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, client redis.Client, state chat.ChatState, req dto.MembersRequest, owner payments.CancellationPayments) {
	ctx := r.Context()
	actor, _ := p.User["userId"].(string)
	id, target := strings.TrimSpace(req.Owner.ID), strings.TrimSpace(req.TargetUserID)
	var result service.EventActionResult
	var code int
	if strings.TrimSpace(req.Action) == "remove" {
		_, code = ApplyEventRemoval(ctx, a.Roles().Outbox, client, state, p.User, id, target, owner)
	} else if strings.TrimSpace(req.Action) == "accept" {
		var approval *service.EventApproval
		approval, code = service.ApproveEventMember(ctx, a.DB, p.User, id, target, payments.ApprovalPayment, payments.FinalizeReservation)
		if code == 200 && approval != nil {
			if approval.Expired {
				if profiles.RefreshEventCounters(ctx, a.DB, []string{target}) != nil || affinity.EventMembersChanged(ctx, a.DB, id, target) != nil {
					w.WriteHeader(503)
					return
				}
			} else {
				outbox := a.Roles().Outbox
				if service.NotifyApproved(ctx, outbox, approval, target, actor) != nil {
					w.WriteHeader(503)
					return
				}
				if !approval.AwaitingPayment {
					chats := state.Chats(a.DB, a.Demo, a.Config.FirebaseEnabled(), p.User)
					if conversations.SyncMainEventChat(ctx, chats, approval.Event, approval.Accepted) != nil || conversations.PostSystemMessage(ctx, chats, id, approval.MemberName+" joined the event.", "member-joined") != 200 || service.NotifyJoined(ctx, outbox, approval, target) != nil {
						w.WriteHeader(503)
						return
					}
				}
				result = service.EventActionResult{Changed: true, Telemetry: "event.member.accepted"}
			}
		}
	} else if action := strings.TrimSpace(req.Action); action == "disqualify" || action == "reinstate" {
		var change *service.EventMemberStatus
		change, code = service.ChangeEventMemberStatus(ctx, a.DB, p.User, id, target, action, payments.FinalizeReservation)
		if code == 200 && change != nil {
			chats := state.Chats(a.DB, a.Demo, a.Config.FirebaseEnabled(), p.User)
			prefix := change.Name + " was " + change.Description
			for _, room := range change.Rooms {
				if conversations.PostSystemMessage(ctx, chats, room, prefix+" the tournament group.", "member-"+action) != 200 {
					w.WriteHeader(503)
					return
				}
			}
			if conversations.PostSystemMessage(ctx, chats, id, prefix+" the event.", "member-"+action) != 200 || service.NotifyEventMemberStatus(ctx, a.Roles().Outbox, change, target, actor) != nil {
				w.WriteHeader(503)
				return
			}
			result = service.EventActionResult{Changed: true, Telemetry: "event.member." + change.Action}
		}
	} else {
		result, code = service.ApplyEventRole(ctx, a.DB, id, actor, target, req.Action)
	}
	if code != 200 {
		w.WriteHeader(code)
		return
	}
	if result.Changed {
		if result.Telemetry != "" {
			amount := int64(1)
			telemetry.Record(ctx, client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: result.Telemetry, Domain: "event", EntityID: id, ActorUserID: actor, Amount: &amount, Tags: map[string]string{"targetUserId": target}})
		}
		if affinity.EventMembersChanged(ctx, a.DB, id, "system") != nil || profiles.RefreshEventSourceCounters(ctx, a.DB, id) != nil {
			w.WriteHeader(503)
			return
		}
	}
	actionResponse(w, r, a, p, req, actor)
}

func actionResponse(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, req dto.MembersRequest, actor string) {
	ctx := r.Context()
	rows, code := service.ActivityRoster(ctx, a.DB, p.User, req, false, false, profiles.GameCard)
	if code == 403 {
		rows = []bson.M{}
	} else if code != 200 {
		w.WriteHeader(code)
		return
	}
	counters, err := profiles.QueryMenuCounters(ctx, a, actor)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, bson.M{"members": rows, "counterOverrides": counters, "group": nil})
}

func ApplyEventRemoval(ctx context.Context, outbox jobs.Outbox, client redis.Client, state chat.ChatState, user bson.M, id, target string, owner payments.CancellationPayments) (bool, int) {
	actor, _ := user["userId"].(string)
	db := outbox.DB
	queue := func() error { return owner.Queue(ctx, outbox, id, []string{target}, actor) }
	cleanup := func(now string) (map[string]string, error) {
		return assets.RemoveEventMembers(ctx, db, id, []string{target}, user, now, outbox, profiles.RefreshAssetCounters)
	}
	var change *service.EventRemoval
	var code int
	if actor == target {
		change, code = service.SuppressEventParticipation(ctx, db, user, id, outbox, cleanup)
	} else {
		change, code = service.RemoveManagedEventMember(ctx, db, user, id, target, outbox, queue, cleanup)
	}
	if code != 200 || change == nil {
		return false, code
	}
	return change.Applied, publishRemoval(ctx, outbox, client, state, user, id, target, change)
}

func publishRemoval(ctx context.Context, outbox jobs.Outbox, client redis.Client, state chat.ChatState, user bson.M, id, target string, change *service.EventRemoval) int {
	actor, _ := user["userId"].(string)
	amount := int64(1)
	db := outbox.DB
	if !change.Repair {
		domain := "event"
		if actor == target {
			domain = "events"
		}
		telemetry.Record(ctx, client, outbox.Demo, nil, admin.AdminTelemetryEvent{EventKey: "event.member.removed", Domain: domain, EntityID: id, ActorUserID: actor, Amount: &amount, Tags: map[string]string{"targetUserId": target}})
	}
	for asset, owner := range change.Assets {
		recordAssetRequests(ctx, client, outbox.Demo, asset, owner)
	}
	if actor == target {
		if len(change.Promoted) == 0 {
			if profiles.RefreshEventCounters(ctx, db, []string{target, change.Successor}) != nil {
				return 503
			}
		} else {
			for _, source := range change.Sources {
				if profiles.RefreshEventSourceCounters(ctx, db, source) != nil {
					return 503
				}
			}
		}
		if change.Repair || change.Pending {
			return 200
		}
	} else if change.Pending {
		if profiles.RefreshEventCounters(ctx, db, append(change.Promoted, target)) != nil {
			return 503
		}
		return 200
	}
	chats := state.Chats(db, outbox.Demo, outbox.Firebase, user)
	for _, room := range change.Tournament {
		roomID, _ := room.Event["sourceId"].(string)
		if conversations.SyncMainEventChat(ctx, chats, room.Event, room.Accepted) != nil {
			return 503
		}
		if room.Removed && conversations.PostSystemMessage(ctx, chats, roomID, change.Name+" was removed from the tournament group.", "member-removed") != 200 {
			return 503
		}
	}
	if conversations.SyncMainEventChat(ctx, chats, change.Event, change.ChatUsers) != nil {
		return 503
	}
	if change.Announce {
		message, kind := change.Name+" was removed from the event.", "member-removed"
		if actor == target {
			message, kind = change.Name+" left the event.", "member-left"
		}
		if conversations.PostSystemMessage(ctx, chats, id, message, kind) != 200 {
			return 503
		}
	}
	if affinity.EventMembersChanged(ctx, db, id, actor) != nil || actor != target && profiles.RefreshEventSourceCounters(ctx, db, id) != nil {
		return 503
	}
	return 200
}
