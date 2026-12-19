package service

import (
	"cmp"
	"context"
	"log/slog"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func ValidateTicket(ctx context.Context, db *mongo.Database, user bson.M, code string, outbox notify.NotificationDelivery) (bson.M, error) {
	now := time.Now()
	result, err := events.CheckIn(ctx, db, code, user, now)
	if err != nil {
		return nil, err
	}
	actor := text(user, "userId")
	response := bson.M{"valid": result.Reason == "valid", "reason": result.Reason, "ticket": nil}
	switch result.Reason {
	case "already_used":
		if result.RecordReplay(ctx, db, actor, now) != nil {
			slog.Warn("Could not record ticket replay")
		}
	case "valid":
		response["ticket"] = ticketPayload(ctx, db, result)
	default:
		return response, nil
	}
	if _, err = outbox.Enqueue(ctx, ticketNotification(result, actor)); err != nil {
		slog.Warn("Could not queue ticket notification")
	}
	return response, nil
}

func ticketPayload(ctx context.Context, db *mongo.Database, result events.CheckInResult) bson.M {
	event, ticket := result.Event, result.Ticket
	uid := text(ticket, "holderUserId")
	var holder bson.M
	err := db.Collection("users").FindOne(ctx, bson.M{"userId": uid}, options.FindOne().SetProjection(bson.M{"name": 1, "initials": 1, "images": 1, "age": 1, "city": 1})).Decode(&holder)
	if err != nil && err != mongo.ErrNoDocuments {
		slog.Warn("Could not load ticket holder")
		holder = nil
	}
	name, role := text(holder, "name"), result.Role
	if role != "Admin" && role != "Manager" || err != nil && err != mongo.ErrNoDocuments {
		role = "Member"
	}
	avatar := ""
	if images := accounts.ProfileStrings(holder["images"]); len(images) > 0 {
		avatar = images[0]
	}
	return bson.M{"code": text(ticket, "code"), "holderUserId": uid, "holderName": cmp.Or(name, uid), "holderInitials": cmp.Or(text(holder, "initials"), util.Initials(name)),
		"holderAvatarUrl": avatar, "holderAge": max(0, accounts.Count(holder["age"])), "holderCity": text(holder, "city"), "holderRole": role,
		"eventId": text(event, "sourceId"), "eventTitle": text(event, "title"), "eventSubtitle": text(event, "subtitle"), "eventTimeframe": text(event, "timeframe"),
		"eventDateLabel": cmp.Or(text(event, "startAtIso"), text(event, "timeframe")), "issuedAtIso": optional(text(ticket, "issuedAtIso")), "usedAtIso": optional(text(ticket, "usedAtIso"))}
}

func ticketNotification(result events.CheckInResult, actor string) notify.NotificationIntent {
	const logo = "/assets/logo/heart.webp"
	id, tid := text(result.Event, "sourceId"), result.TicketID()
	kind, title, body := "event-ticket-checked-in", "Ticket checked in", "Your ticket was checked in."
	payload := map[string]string{"eventId": id, "eventTitle": cmp.Or(text(result.Event, "title"), "Event"), "eventScope": "tickets", "usedAtIso": text(result.Ticket, "usedAtIso"), "ticketStatus": "checked-in", "notification_message_key": "notification.ticket.checked.in.message"}
	if result.Reason == "already_used" {
		kind, title, body = "event-ticket-replay-warning", "Ticket reuse warning", "This ticket was already used."
		payload["ticketId"], payload["ticketStatus"], payload["actorUserId"] = tid, "already-used", actor
		payload["notification_message_key"], payload["notification_tone"] = "notification.ticket.reuse.message", "warning"
		payload["notification_aggregation_key"] = "event-ticket-replay:" + tid
	}
	return notify.NotificationIntent{Type: kind, EntityType: "event", EntityID: id, RecipientScope: "ticket-holder", RecipientUserIDs: []string{text(result.Ticket, "holderUserId")}, Title: title, Body: body, ClickURL: "/game", IconURL: cmp.Or(text(result.Event, "imageUrl"), logo), BadgeURL: logo, Tag: kind + "-" + tid, Payload: payload, CreatedUser: actor}
}
