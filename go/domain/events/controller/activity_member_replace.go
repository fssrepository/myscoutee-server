package controller

import (
	"context"
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	admin "github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	chatservice "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	conversations "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/service"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"net/http"
	"strings"
)

func replaceMembers(w http.ResponseWriter, r *http.Request, a account.Accounts, principal *account.Principal, state chat.ChatState, owner payments.CancellationPayments) {
	var q dto.MembersReplaceRequest
	if json.NewDecoder(r.Body).Decode(&q) != nil {
		w.WriteHeader(400)
		return
	}
	outbox := a.Roles().Outbox
	chats := state.Chats(a.DB, a.Demo, outbox.Firebase, principal.User)
	w.WriteHeader(applyMemberReplacement(r.Context(), outbox, chats, q, owner))
}

func recordAssetRequests(ctx context.Context, client redis.Client, demo bool, id, owner string) {
	amount := int64(1)
	telemetry.Record(ctx, client, demo, nil, admin.AdminTelemetryEvent{EventKey: "asset.requests.changed", Domain: "assets", EntityID: id, ActorUserID: owner, Amount: &amount})
}

func applyMemberReplacement(ctx context.Context, outbox jobs.Outbox, chats chatservice.Chats, q dto.MembersReplaceRequest, owner payments.CancellationPayments) int {
	client, user := chats.Redis, chats.Profile
	db := outbox.DB
	actor, _ := user["userId"].(string)
	event, stage, id := strings.TrimSpace(q.EventID), strings.TrimSpace(q.SubEventID), strings.TrimSpace(q.Owner.ID)
	if strings.TrimSpace(q.Owner.Kind) == "asset" && id != "" && event != "" && stage != "" {
		change, code := assets.ReplaceScopedAssetMembers(ctx, db, id, event, stage, actor, q.Members)
		if code != 200 {
			return code
		}
		if change.Notify(ctx, db, event, stage, actor, outbox) != nil {
			return 503
		}
		owner, _ := change.After["ownerUserId"].(string)
		recordAssetRequests(ctx, client, outbox.Demo, id, owner)
		return 200
	}
	return service.ReplaceMembers(ctx, db, user, q, func(p *service.MemberReplacement, c *service.ReplacementChanges) int {
		if p.Kind == "event" && p.CanManage && len(c.Removed) > 0 {
			var targets []string
			for _, uid := range c.Removed {
				if uid != p.Actor {
					targets = append(targets, uid)
				}
			}
			if owner.Queue(ctx, outbox, id, targets, p.Actor) != nil {
				return 503
			}
		}
		if len(c.Members) > 0 {
			if code := p.Save(ctx, db, c); code != 200 {
				return code
			}
			if p.Kind == "event" && affinity.EventMembersChanged(ctx, db, id, p.Actor) != nil || p.Kind == "asset" && affinity.AssetRequestsChanged(ctx, db, id, p.Actor) != nil {
				return 503
			}
			amount := int64(len(c.Members))
			telemetry.Record(ctx, client, outbox.Demo, nil, admin.AdminTelemetryEvent{EventKey: "event.members.changed", Domain: p.Kind, EntityID: id, ActorUserID: p.Actor, Amount: &amount})
		}
		switch p.Kind {
		case "asset":
			if len(p.Source) > 0 && assets.SyncRequestsFromMembers(ctx, db, p.Source, c.Members) != nil {
				return 503
			}
		case "event":
			synced, err := assets.RemoveEventMembers(ctx, db, id, c.Removed, user, c.At, outbox, profiles.RefreshAssetCounters)
			if err != nil {
				return 503
			}
			for asset, owner := range synced {
				recordAssetRequests(ctx, client, outbox.Demo, asset, owner)
			}
			audience, messages, err := p.FinishEvent(ctx, db, c, outbox, payments.FinalizeReservation)
			if err != nil {
				return 503
			}

			if len(audience) > 0 && conversations.SyncMainEventChat(ctx, chats, p.Source, audience) != nil {
				return 503
			}
			for _, message := range messages {
				if code := conversations.PostSystemMessage(ctx, chats, id, message.Body, message.Kind); code != 200 {
					return code
				}
			}
			if profiles.RefreshEventSourceCounters(ctx, db, id) != nil {
				return 503
			}
		default:
			if p.RefreshParent(ctx, db) != nil {
				return 503
			}
		}
		return 200
	})
}
