package controller

import (
	"cmp"
	"context"
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	admin "github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	chats "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	campaigns "github.com/fssrepository/myscoutee-server/go/domain/campaigns/service"
	conversations "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
	content "github.com/fssrepository/myscoutee-server/go/domain/content/service"
	messages "github.com/fssrepository/myscoutee-server/go/domain/email/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/mapper"
	feedback "github.com/fssrepository/myscoutee-server/go/domain/feedback/service"
	payment "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"net/http"
	"slices"
	"strconv"
	"strings"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/service"
)

func Scheduler() service.EventScheduler {
	return service.EventScheduler{Following: profiles.RefreshForViewers, Feedback: feedback.ProjectFeedbackEligibility, Meetings: func(ctx context.Context, db *mongo.Database, id, title, stamp string, tables [][]string) error {
		return affinity.RecordMeetings(ctx, db, id, title, stamp, tables, profiles.RefreshForViewers)
	}, MembersChanged: affinity.EventMembersChanged, Graph: affinity.RelevantGraph, Campaigns: affinity.CampaignGraphs, Refresh: profiles.RefreshEventCounters}
}

func LifecycleWork() service.EventLifecycleWork {
	return service.EventLifecycleWork{Reminders: messages.SyncEventStageReminders, Project: conversations.ProjectAttachment, Schedule: messages.ScheduleEventLifecycleChange, Enqueue: affinity.EventChanged, Refresh: profiles.RefreshEventSourceCounters}
}

func RegisterEvents(mux *http.ServeMux, a *auth.Auth, client redis.Client, state chat.ChatState, owner payment.CancellationPayments) {
	registerLeaderboard(mux, a)
	registerResources(mux, a)
	mux.HandleFunc("GET /activities/events/mingle/state", a.Require(mingleState))
	mux.HandleFunc("POST /activities/events/mingle/action", a.Require(mingleAction))
	mux.HandleFunc("GET /activities/events/calendar/export", a.Require(exportCalendar))
	registerTournamentGroups(mux, a)
	mux.HandleFunc("POST /activities/events/sync", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		var q *dto.EventSyncRequest
		if json.NewDecoder(r.Body).Decode(&q) != nil {
			w.WriteHeader(400)
			return
		}
		if q == nil {
			w.WriteHeader(200)
			return
		}
		result, code := SyncEvent(r.Context(), accounts, p.User, client, q)
		if result == nil || code != 200 {
			w.WriteHeader(code)
			return
		}
		bootstrap.JSON(w, 200, result)
	}))
	mux.HandleFunc("POST /activities/events/explore", a.Require(exploreEvents))
	mux.HandleFunc("POST /activities/events/filter", a.Require(filterEvents))
	mux.HandleFunc("GET /activities/events", a.Require(listEvents("items")))
	mux.HandleFunc("GET /activities/events/attending", a.Require(listEvents("attending")))
	mux.HandleFunc("GET /activities/events/hosting", a.Require(listEvents("my-events")))
	mux.HandleFunc("GET /activities/events/invitations", a.Require(listEvents("invitations")))
	mux.HandleFunc("GET /activities/events/trash", a.Require(listEvents("trash")))
	mux.HandleFunc("POST /activities/events/stage-action", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		stageAction(w, r, accounts, p, client, state)
	}))
	mux.HandleFunc("POST /activities/events/sub-events", a.Require(subEvents))
	mux.HandleFunc("GET /activities/events/detail", a.Require(eventRead(false)))
	mux.HandleFunc("GET /activities/events/invitation-context", a.Require(eventRead(true)))
	mux.HandleFunc("POST /activities/events/take-over", a.Require(takeOverEvent))
	mux.HandleFunc("POST /activities/events/publish", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		publication(w, r, accounts, p, client, state, true)
	}))
	mux.HandleFunc("POST /activities/events/unpublish", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		publication(w, r, accounts, p, client, state, false)
	}))
	mux.HandleFunc("POST /activities/events/restore", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		restoreEvent(w, r, accounts, p, state)
	}))
	mux.HandleFunc("POST /activities/events/trash", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		leaveEvent(w, r, accounts, p, client, state, false, owner)
	}))
	mux.HandleFunc("POST /activities/events/cancel", a.Require(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		leaveEvent(w, r, accounts, p, client, state, true, owner)
	}))
	mux.HandleFunc("POST /activities/events/checkout/slots", a.Require(checkoutSlots))
	mux.HandleFunc("POST /activities/events/watch", a.Require(watchEvent(true)))
	mux.HandleFunc("POST /activities/events/unwatch", a.Require(watchEvent(false)))
}

func ListReads() service.EventListReads {
	return service.EventListReads{Weights: affinity.ViewerWeights, CardStates: payment.LoadCardStates, PendingJoins: payment.PendingEventJoinIDs}
}

func exploreEvents(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var q dto.EventsExploreQuery
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	page, status := ListReads().Explore(r.Context(), a.DB, p.User, q)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, page)
}
func filterEvents(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var q dto.EventsFilterRequest
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	page, err := ListReads().Filter(r.Context(), a.DB, p.User, q)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	uid, _ := p.User["userId"].(string)
	page["eventCounters"], err = profiles.StoredEventCounters(r.Context(), a.DB, uid)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, page)
}

func listEvents(kind string) func(http.ResponseWriter, *http.Request, account.Accounts, *account.Principal) {
	return func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		q := r.URL.Query()
		if !q.Has("userId") {
			w.WriteHeader(400)
			return
		}
		var limit *int32
		if raw := q.Get("limit"); raw != "" {
			n, err := strconv.ParseInt(raw, 10, 32)
			if err != nil {
				w.WriteHeader(400)
				return
			}
			size := int32(n)
			limit = &size
		}
		result, err := ListReads().List(r.Context(), a.DB, p.User, kind, limit, q.Get("cursor"))
		if err != nil {
			w.WriteHeader(503)
			return
		}
		bootstrap.JSON(w, 200, result)
	}
}

func watchEvent(watch bool) func(http.ResponseWriter, *http.Request, account.Accounts, *account.Principal) {
	return func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		var req struct {
			SourceID string `json:"sourceId"`
		}
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		ctx := r.Context()
		result, status := service.WatchEvent(ctx, a.DB, p.User, req.SourceID, watch)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		uid, _ := p.User["userId"].(string)
		if result["changed"] == true && profiles.RefreshEventCounters(ctx, a.DB, []string{uid}) != nil {
			w.WriteHeader(503)
			return
		}
		counters, err := profiles.StoredEventCounters(ctx, a.DB, uid)
		if err != nil {
			w.WriteHeader(503)
			return
		}
		result["eventCounters"] = counters
		bootstrap.JSON(w, 200, result)
	}
}

func checkoutSlots(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var query dto.CheckoutSlotsQuery
	if json.NewDecoder(r.Body).Decode(&query) != nil {
		w.WriteHeader(400)
		return
	}
	ctx := r.Context()
	parent, id, err := service.CheckoutParent(ctx, a.DB, p.User, query.EventID)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if parent == nil {
		w.WriteHeader(200)
		return
	}
	uid, _ := p.User["userId"].(string)
	basket, err := payment.LoadBasket(ctx, a.DB, uid, id)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	reservations, err := payment.ActiveReservations(ctx, a.DB, id)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	result, err := service.CheckoutSlots(ctx, a.DB, parent, id, uid, query, basket, reservations)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}

type lifecycleRequest struct {
	payment.EventActionRequest
	RemoveMembershipOnly bool   `json:"removeMembershipOnly"`
	CheckoutSessionID    string `json:"checkoutSessionId"`
	CheckoutResultState  string `json:"checkoutResultState"`
}

func leaveEvent(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, client redis.Client, state chat.ChatState, cancel bool, owner payment.CancellationPayments) {
	var req lifecycleRequest
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	ctx := r.Context()
	plan, err := service.PrepareEventAction(ctx, a.DB, p.User, strings.TrimSpace(req.SourceID))
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if plan == nil {
		w.WriteHeader(200)
		return
	}
	outbox := a.Roles().Outbox
	if cancel {
		result, err := plan.CancelAsOrganizer(ctx, a.DB, p.User, a.Demo, affinity.EventChanged, messages.SuspendEventStageReminders)
		if err != nil {
			w.WriteHeader(503)
			return
		}
		if result != nil {
			bootstrap.JSON(w, 200, result)
			return
		}
		if status := payment.RequestParticipantCancellation(ctx, outbox, plan.ID, plan.Actor); status != 200 {
			w.WriteHeader(status)
			return
		}
	} else if plan.Admin && !req.RemoveMembershipOnly {
		result, status := plan.TrashAsOrganizer(ctx, a.DB, p.User, a.Demo, LifecycleWork(), func() int {
			return payment.CancelEventBooking(ctx, a.DB, p.User, plan.Event, strings.TrimSpace(req.SlotSourceID), a.Demo)
		})
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		bootstrap.JSON(w, 200, result)
		return
	}
	changed, status := ApplyEventRemoval(ctx, outbox, client, state, p.User, plan.ID, plan.Actor, owner)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	session := cmp.Or(strings.TrimSpace(req.CheckoutSessionID), strings.TrimSpace(req.PaymentSessionID))
	if checkout := strings.TrimSpace(req.CheckoutState); checkout != "" && (changed || plan.CanClearReservation()) {
		_, err = payment.UpdateBasketState(ctx, a.DB, p.User, dto.CheckoutStateChange{SourceID: plan.ID, CheckoutState: checkout, ResultState: cmp.Or(strings.TrimSpace(req.CheckoutResultState), "deleted"), CheckoutSessionID: session})
		if err != nil {
			w.WriteHeader(503)
			return
		}
	}
	result, err := plan.LeaveResult(ctx, a.DB, strings.TrimSpace(req.SlotSourceID), session, changed, cancel)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func restoreEvent(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, state chat.ChatState) {
	var req lifecycleRequest
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	ctx := r.Context()
	plan, err := service.PrepareEventAction(ctx, a.DB, p.User, strings.TrimSpace(req.SourceID))
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if plan == nil {
		w.WriteHeader(200)
		return
	}
	result, joined, code := plan.Restore(ctx, a.DB, p.User, LifecycleWork())
	if code != 200 {
		w.WriteHeader(code)
		return
	}
	if joined != nil {
		chats := state.Chats(a.DB, a.Demo, a.Config.FirebaseEnabled(), p.User)
		if affinity.EventMembersChanged(ctx, a.DB, plan.ID, plan.Actor) != nil || conversations.SyncMainEventChat(ctx, chats, joined.Event, joined.Accepted) != nil || joined.MemberName != "" && conversations.PostSystemMessage(ctx, chats, plan.ID, joined.MemberName+" joined the event.", "member-joined") != 200 {
			w.WriteHeader(503)
			return
		}
	}
	if !plan.Admin && result["changed"] == true && profiles.RefreshEventCounters(ctx, a.DB, []string{plan.Actor}) != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func publication(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, client redis.Client, state chat.ChatState, publish bool) {
	var req lifecycleRequest
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	plan, err := service.PrepareEventAction(r.Context(), a.DB, p.User, strings.TrimSpace(req.SourceID))
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if plan == nil {
		w.WriteHeader(403)
		return
	}
	var result bson.M
	var code int
	if publish {
		result, code = publishEvent(r.Context(), a, p.User, client, state, plan)
	} else {
		result, code = plan.Unpublish(r.Context(), a.DB, p.User, LifecycleWork())
	}
	if code != 200 {
		w.WriteHeader(code)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func ReopeningEffects(ctx context.Context, a account.Accounts, user bson.M, id string) service.ReopeningEffects {
	return service.ReopeningEffects{Reservations: payment.RetireCancelledReservations, Counters: profiles.RefreshEventCounters, MembersChanged: affinity.EventMembersChanged,
		Cleanup: func(ids []string, now string) error {
			_, err := assets.RemoveEventMembers(ctx, a.DB, id, ids, user, now, a.Roles().Outbox, profiles.RefreshAssetCounters)
			return err
		}}
}

func publishEvent(ctx context.Context, a account.Accounts, user bson.M, client redis.Client, state chat.ChatState, plan *service.EventAction) (bson.M, int) {
	id, actor := plan.ID, plan.Actor
	work := LifecycleWork()
	effects := ReopeningEffects(ctx, a, user, id)
	if result, code := plan.PreparePublication(ctx, a.DB, user, effects); result != nil || code != 200 {
		return result, code
	}
	changed := service.StoredStatus(plan.Event) != "A"
	if code := plan.SavePublication(ctx, a.DB, work, changed); code != 200 {
		return nil, code
	}
	repaired, code := plan.EnsureCreatorAdmin(ctx, a.DB, effects, payment.FinalizeReservation, work)
	if code != 200 {
		return nil, code
	}
	if repaired {
		amount := int64(1)
		telemetry.Record(ctx, client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: "event.members.changed", Domain: "event", EntityID: id, ActorUserID: actor, Amount: &amount})
	}
	if plan.Event["generated"] != true {
		if code = content.RegisterEvent(ctx, a.DB, plan.Event, work.Refresh); code != 200 {
			return nil, code
		}
	}
	if changed {
		if code = deliverPublication(ctx, a, user, client, state, plan, work); code != 200 {
			return nil, code
		}
	}
	return plan.PublicationResult(ctx, a.DB, work, "publish", changed)
}

func deliverPublication(ctx context.Context, a account.Accounts, user bson.M, client redis.Client, state chat.ChatState, plan *service.EventAction, work service.EventLifecycleWork) int {
	id, actor := plan.ID, plan.Actor
	event, err := service.JoinEventRecord(ctx, a.DB, id, false)
	if err != nil || event == nil || event["workspaceGroupId"] != user["workspaceGroupId"] {
		return 503
	}
	snapshot, err := service.JoinSnapshot(ctx, a.DB, id)
	if err != nil {
		return 503
	}
	outbox := a.Roles().Outbox
	var created []string
	if event["generated"] != true {
		accepted, _ := snapshot["acceptedMemberUserIds"].([]string)
		if len(accepted) == 0 {
			return 503
		}
		chats := state.Chats(a.DB, a.Demo, a.Config.FirebaseEnabled(), user)
		created, err = conversations.SyncPublishedMainEventChat(ctx, chats, event, accepted)
		if err != nil {
			return 503
		}
	}
	if plan.UpdateChatStatus(ctx, a.DB, "A") != nil {
		return 503
	}
	if slices.Contains(created, actor) && plan.NotifyPendingInvitees(ctx, outbox, event) != nil {
		return 503
	}
	watchers, err := service.WatchlistAudience(ctx, a.DB, event, snapshot, actor)
	if err != nil {
		return 503
	}
	title, _ := event["title"].(string)
	if messages.ScheduleWatchlistChange(ctx, a.DB, id, title, actor, watchers, []string{"modified"}) != nil {
		return 503
	}
	if code := plan.DeliverLifecycle(ctx, a.DB, work); code != 200 {
		return code
	}
	if service.NotifyTournamentStartReview(ctx, outbox, event, snapshot, actor) != nil {
		return 503
	}
	if event["autoInviter"] == true && service.StoredStatus(event) == "A" {
		_, code := Scheduler().GeneratePriorityPlans(ctx, outbox, client, bson.M{"sourceId": id, "workspaceGroupId": event["workspaceGroupId"]})
		return code
	}
	return 200
}

func takeOverEvent(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var req lifecycleRequest
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	plan, err := service.PrepareEventAction(r.Context(), a.DB, p.User, strings.TrimSpace(req.SourceID))
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if plan == nil {
		w.WriteHeader(403)
		return
	}
	w.WriteHeader(plan.TakeOver(r.Context(), a.DB, p.User, LifecycleWork()))
}

func eventRead(invitation bool) func(http.ResponseWriter, *http.Request, account.Accounts, *account.Principal) {
	return func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		q := r.URL.Query()
		if !q.Has("userId") || !q.Has("eventId") {
			w.WriteHeader(400)
			return
		}
		ctx := r.Context()
		record, err := service.LoadEventDetail(ctx, a.DB, p.User, q.Get("eventId"))
		if err != nil {
			w.WriteHeader(503)
			return
		}
		if record == nil {
			if !invitation {
				w.WriteHeader(404)
			}
			return
		}
		if !invitation {
			bootstrap.JSON(w, 200, record)
			return
		}
		req := dto.MembersRequest{Owner: dto.MemberOwner{Kind: "event", ID: record.ID}}
		members, code := service.ActivityRoster(ctx, a.DB, p.User, req, false, false, profiles.GameCard)
		if code == 403 {
			members = []bson.M{}
		} else if code != 200 {
			w.WriteHeader(code)
			return
		}
		uid, _ := p.User["userId"].(string)
		basket, err := payment.LoadBasket(ctx, a.DB, uid, record.ID)
		if err != nil {
			w.WriteHeader(503)
			return
		}
		offer, code := payment.InvitationPricing(ctx, a.DB, record.ID, uid)
		if code != 200 {
			w.WriteHeader(code)
			return
		}
		bootstrap.JSON(w, 200, bson.M{"record": record, "members": members, "checkoutBasket": basket, "vipPricingOffer": offer})
	}
}

func subEvents(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var q dto.EventSubEventsQuery
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	result, code := service.LoadSubEvents(r.Context(), a.DB, p.User, q)
	if code != 200 || result == nil {
		w.WriteHeader(code)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func RoomChat(c chats.Chats) service.RoomChatSync {
	return func(ctx context.Context, a service.RoomAssignment, body, kind string) int {
		if conversations.SyncMainEventChat(ctx, c, a.Room, a.Members) != nil {
			return 503
		}
		id, _ := a.Room["sourceId"].(string)
		return conversations.EnsureInitialSystemMessage(ctx, c, id, body, kind)
	}
}

func stageAction(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, client redis.Client, state chat.ChatState) {
	var q dto.EventStageActionRequest
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	ctx := r.Context()
	change, code := service.PrepareStageAction(ctx, a.DB, p.User, q)
	if code != 200 || change == nil {
		w.WriteHeader(code)
		return
	}
	if !change.Allowed {
		bootstrap.JSON(w, 200, change.Result())
		return
	}
	if code = change.Save(ctx, a.DB, LifecycleWork()); code != 200 {
		w.WriteHeader(code)
		return
	}
	d, err := change.Delivery(ctx, a.DB, p.User)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	chat := state.Chats(a.DB, a.Demo, a.Config.FirebaseEnabled(), p.User)
	outbox := a.Roles().Outbox
	if d.Action == "start-tournament" {
		filter := bson.M{"sourceId": change.Owner, "workspaceGroupId": p.User["workspaceGroupId"]}
		rooms, status := Scheduler().GenerateRandomPlans(ctx, outbox, p.User, filter, true, RoomChat(chat))
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		d.Messages = append(d.Messages, rooms...)
	}
	if d.Notify(ctx, outbox) != nil {
		w.WriteHeader(503)
		return
	}
	if code = conversations.PostSystemMessage(ctx, chat, d.EventID, d.Chat, d.Action); code != 200 {
		w.WriteHeader(code)
		return
	}
	amount := int64(1)
	telemetry.Record(ctx, client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: "event.stage.action", Domain: "events", EntityID: d.EventID, ActorUserID: d.Actor, Amount: &amount, Tags: map[string]string{"action": d.Action, "stageStatus": d.Status, "stageId": d.StageID}})
	bootstrap.JSON(w, 200, change.Result())
}

func matchesBookingSlot(booking bson.M, q *dto.EventSyncRequest) bool {
	slot := ""
	if q.NextSlot != nil && q.NextSlot.ID != nil {
		slot = strings.TrimSpace(*q.NextSlot.ID)
	}
	storedSlot, _ := booking["slotSourceId"].(string)
	return booking != nil && strings.TrimSpace(storedSlot) == slot
}

func SyncEvent(ctx context.Context, a account.Accounts, user bson.M, client redis.Client, q *dto.EventSyncRequest) (*dto.Event, int) {
	reads := service.EventSyncReads{Scores: affinity.EventScores, ValidateCampaign: campaigns.ValidateEventCampaign}
	plan, code := reads.Prepare(ctx, a.DB, user, q)
	if code != 200 || plan == nil {
		return nil, code
	}
	id, actor := plan.ID, plan.Actor
	result := func(row, snapshot bson.M) (*dto.Event, int) {
		mapping := mapper.MappingContext{Viewer: user, Snapshots: map[string]bson.M{id: snapshot}}
		card, err := mapping.Event(row)
		if err != nil {
			return nil, 503
		}
		return card, 200
	}
	if plan.Unchanged {
		snapshot, err := service.JoinSnapshot(ctx, a.DB, id)
		if err != nil {
			return nil, 503
		}
		return result(plan.Event, snapshot)
	}
	session := ""
	if q.PaymentSessionID != nil {
		session = strings.TrimSpace(*q.PaymentSessionID)
	}
	booking, code := payment.EventPayment(ctx, a.DB, session, actor, id)
	if code != 200 {
		return nil, code
	}
	if session != "" && !matchesBookingSlot(booking, q) {
		return nil, 403
	}
	if code = plan.Save(ctx, a.DB); code != 200 {
		return nil, code
	}
	work := LifecycleWork()
	if service.StoredStatus(plan.Event) != "DR" && plan.Event["generated"] != true {
		if code = content.RegisterEvent(ctx, a.DB, plan.Event, work.Refresh); code != 200 {
			return nil, code
		}
	}
	action := service.EventAction{ID: id, Actor: actor, Event: plan.Event, Admin: true}
	repaired, code := action.EnsureCreatorAdmin(ctx, a.DB, ReopeningEffects(ctx, a, user, id), payment.FinalizeReservation, work)
	if code != 200 {
		return nil, code
	}
	amount := int64(1)
	if repaired {
		telemetry.Record(ctx, client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: "event.members.changed", Domain: "event", EntityID: id, ActorUserID: actor, Amount: &amount})
	}
	saved, preferred, snapshot, err := plan.Canonical(ctx, a.DB)
	if err != nil || plan.SyncMainRuntime(ctx, a.DB) != nil || work.Enqueue(ctx, a.DB, id, actor) != nil || plan.RetireDefinitions(ctx, a.DB) != nil {
		return nil, 503
	}
	if len(plan.Reasons) > 0 {
		title, _ := plan.Event["title"].(string)
		if messages.ScheduleEventDefinitionChange(ctx, a.DB, id, title, actor, plan.Audience(snapshot), plan.Reasons) != nil {
			return nil, 503
		}
	}
	if len(plan.PublicReasons) > 0 {
		watchers, err := service.WatchlistAudience(ctx, a.DB, preferred, snapshot, actor)
		title, _ := preferred["title"].(string)
		if err != nil || len(watchers) > 0 && messages.ScheduleWatchlistChange(ctx, a.DB, id, title, actor, watchers, plan.PublicReasons) != nil {
			return nil, 503
		}
	}
	telemetry.Record(ctx, client, a.Demo, nil, admin.AdminTelemetryEvent{EventKey: "event.synced", Domain: "events", EntityID: id, ActorUserID: actor, Amount: &amount, Tags: plan.Tags(q)})
	if !plan.Published && work.Reminders(ctx, a.DB, saved, actor) != nil {
		return nil, 503
	}
	if plan.RefreshGroupCounts(ctx, a.DB) != nil || plan.SyncTickets(ctx, a.DB, work) != nil || plan.NotifyTicketing(ctx, a.Roles().Outbox, snapshot) != nil {
		return nil, 503
	}
	if code = payment.RecordSyncedBooking(ctx, a.DB, user, booking, q); code != 200 {
		return nil, code
	}
	return result(saved, snapshot)
}
