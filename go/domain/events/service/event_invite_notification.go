package service

import (
	"cmp"
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	"github.com/fssrepository/myscoutee-server/go/domain/events/document"
	"go.mongodb.org/mongo-driver/v2/bson"
	"strconv"
)

func NotifyInvitees(ctx context.Context, outbox notify.NotificationDelivery, event bson.M, invited []string, actor string) error {
	ids := []string{}
	for _, uid := range util.DistinctIDs(invited) {
		if uid != actor {
			ids = append(ids, uid)
		}
	}
	if len(ids) == 0 || event == nil {
		return nil
	}
	title := cmp.Or(memberText(event, "title"), "New event invitation")
	location, id := memberText(event, "location"), memberText(event, "sourceId")
	body, key := "Event invitation", "notification.kind.event-invite.message"
	if location != "" {
		body = "Invitation · " + location
		key += ".location"
	}
	payload := map[string]string{"eventId": id, "eventTitle": title, "location": location, "startAtIso": memberText(event, "startAtIso"), "eventScope": "invitations", "invitationOccurrenceId": util.UUID(), "notification_message_key": key, "senderUserId": actor}
	for _, k := range []string{"updatedDate", "createdDate", "startAtIso"} {
		if t := util.ParseExactInstant(memberText(event, k)); t != nil {
			if t.UnixMilli() > 0 {
				payload["timestampMillis"] = strconv.FormatInt(t.UnixMilli(), 10)
			}
			break
		}
	}
	_, err := outbox.Enqueue(ctx, notify.NotificationIntent{Type: "event-invite", EntityType: "event", EntityID: id, RecipientScope: "invitees", RecipientUserIDs: ids, Title: title, Body: body, ClickURL: "/game", IconURL: memberText(event, "imageUrl"), Tag: "event-invite-" + id, Payload: payload, CreatedUser: actor})
	return err
}

func notifyJoinRequestChanged(ctx context.Context, outbox notify.NotificationDelivery, event, user bson.M, admins []string, now string, cancelled bool) error {
	uid, id := memberText(user, "userId"), memberText(event, "sourceId")
	recipients := []string{}
	for _, admin := range util.DistinctIDs(admins) {
		if admin != uid {
			recipients = append(recipients, admin)
		}
	}
	if len(recipients) == 0 {
		return nil
	}
	title := cmp.Or(memberText(event, "title"), "New event invitation")
	kind, action, tone, badge, label, stamp, body := "event-admin-join-request", "requested", "accent", "pending", "Pending", "requestedAtIso", "Join request received."
	if cancelled {
		kind += "-cancelled"
		action, tone, badge, label, stamp, body = "cancelled", "warning", "cancelled", "Cancelled", "cancelledAtIso", "Join request cancelled."
	}
	payload := map[string]string{
		"eventId": id, "eventTitle": title, "eventScope": "members", "memberUserId": uid, "memberName": cmp.Or(memberText(user, "name"), uid),
		"membershipAction": action, "senderUserId": uid, "notification_tone": tone, "notification_message_key": "notification.event.join." + action + ".message",
		"notification_status_badge_key": "notification.event.join." + badge + ".badge", "notification_status_badge_fallback": label, "notification_status_badge_tone": tone,
		"joinRequestOccurrenceId": util.UUID(), stamp: now,
	}
	_, err := outbox.Enqueue(ctx, notify.NotificationIntent{Type: kind, EntityType: "event", EntityID: id, RecipientScope: "event-admins", RecipientUserIDs: recipients, Title: title, Body: body, ClickURL: "/game", IconURL: memberText(event, "imageUrl"), Tag: kind + "-" + id + "-" + uid, Payload: payload, CreatedUser: uid})
	return err
}

func NotifyApproved(ctx context.Context, outbox notify.NotificationDelivery, a *EventApproval, target, actor string) error {
	id := memberText(a.Event, "sourceId")
	title := cmp.Or(memberText(a.Event, "title"), "New event invitation")
	const kind = "event-member-approved"
	_, err := outbox.Enqueue(ctx, notify.NotificationIntent{
		Type: kind, EntityType: "event", EntityID: id, RecipientScope: "event-member", RecipientUserIDs: []string{target}, Title: title,
		Body: "Your request to join " + title + " was approved.", ClickURL: "/game", IconURL: memberText(a.Event, "imageUrl"),
		Tag: kind + "-" + id + "-" + target, CreatedUser: actor, Payload: map[string]string{
			"eventId": id, "eventTitle": title, "eventScope": "members", "memberUserId": target, "membershipAction": "approved",
			"notification_tone": "success", "notification_status_badge_fallback": "Approved", "notification_status_badge_tone": "success",
			"approvalOccurrenceId": util.UUID(), "senderUserId": actor, "approvedAtIso": a.At,
		}})
	return err
}

func NotifyJoined(ctx context.Context, outbox notify.NotificationDelivery, a *EventApproval, target string) error {
	if len(a.Recipients) == 0 {
		return nil
	}
	id := memberText(a.Event, "sourceId")
	title := cmp.Or(memberText(a.Event, "title"), "New event invitation")
	kind, heading, body, tag := "event-member-joined", title, a.MemberName+" joined "+title+".", "event-member-joined-"+id+"-"+target
	payload := map[string]string{"eventId": id, "eventTitle": title, "eventScope": "members", "memberUserId": target, "memberName": a.MemberName, "notification_tone": "accent"}
	if a.Invitation {
		kind, heading, body, tag = "event-invitation-accepted", "Event invitation accepted", a.MemberName+" accepted the invitation to "+title+".", "event-invitation-accepted-"+id+"-"+target
		payload["membershipAction"], payload["acceptedAtIso"] = "accepted", a.At
	} else {
		occurrence := util.UUID()
		tag += "-" + occurrence
		payload["membershipAction"], payload["joinOccurrenceId"], payload["joinedAtIso"] = "joined", occurrence, a.At
	}
	_, err := outbox.Enqueue(ctx, notify.NotificationIntent{Type: kind, EntityType: "event", EntityID: id, RecipientScope: "event-participants", RecipientUserIDs: a.Recipients, Title: heading, Body: body, ClickURL: "/game", IconURL: memberText(a.Event, "imageUrl"), Tag: tag, CreatedUser: target, Payload: payload})
	return err
}

func NotifyEventMemberStatus(ctx context.Context, outbox notify.NotificationDelivery, change *EventMemberStatus, target, actor string) error {
	id := memberText(change.Event, "sourceId")
	title := cmp.Or(memberText(change.Event, "title"), "New event invitation")
	kind := "event-member-" + change.Action
	tone, targetRole, occurrenceKey, stampKey := "warning", "affected-member", "membershipOccurrenceId", "changedAtIso"
	switch change.Action {
	case "reinstated":
		tone = "success"
	case "removed":
		targetRole, occurrenceKey, stampKey = "removed-member", "removalOccurrenceId", "removedAtIso"
	case "left":
		occurrenceKey, stampKey = "leaveOccurrenceId", "leftAtIso"
	}
	occurrence := util.UUID()
	send := func(role, scope, body string, users []string) error {
		if len(users) == 0 {
			return nil
		}
		payload := map[string]string{"eventId": id, "parentEventId": id, "eventTitle": title, "eventScope": "members", "memberUserId": target, "memberName": change.Name, "membershipAction": change.Action, "notification_tone": tone, occurrenceKey: occurrence, "senderUserId": actor, stampKey: change.At, "recipientRole": role}
		tag := kind + "-" + id + "-" + target
		if role == "event-participant" && (change.Action == "removed" || change.Action == "left") {
			tag += "-" + occurrence
		}
		_, err := outbox.Enqueue(ctx, notify.NotificationIntent{Type: kind, EntityType: "event", EntityID: id, RecipientScope: scope, RecipientUserIDs: users, Title: title, Body: body, ClickURL: "/game", IconURL: memberText(change.Event, "imageUrl"), Tag: tag, CreatedUser: actor, Payload: payload})
		return err
	}
	if actor != target {
		if err := send(targetRole, targetRole, "You were "+change.Description+" "+title+".", []string{target}); err != nil {
			return err
		}
	}
	audience := []string{}
	for _, uid := range change.Accepted {
		if uid != target && uid != actor {
			audience = append(audience, uid)
		}
	}
	body := change.Name + " was " + change.Description + " " + title + "."
	if change.Action == "left" {
		body = change.Name + " left " + title + "."
	}
	return send("event-participant", "event-participants", body, audience)
}

func (a *EventAction) NotifyPendingInvitees(ctx context.Context, outbox notify.NotificationDelivery, event bson.M) error {
	ids, _ := a.Before["invitedMemberUserIds"].([]string)
	recipients := []string{}
	for _, uid := range ids {
		if joinHas(a.Before, "pendingMemberUserIds", uid) {
			recipients = append(recipients, uid)
		}
	}
	return NotifyInvitees(ctx, outbox, event, recipients, a.Actor)
}

func NotifyTournamentStartReview(ctx context.Context, outbox notify.NotificationDelivery, event, snapshot bson.M, actor string) error {
	stages, _ := event["subEvents"].(bson.A)
	first := firstTournamentStage(stages)
	if StoredStatus(event) != "A" || first == nil || document.StageStatus(first) != "RS" {
		return nil
	}
	admins, _ := snapshot["admins"].([]string)
	recipients := util.DistinctIDs(append(admins, memberText(event, "creatorUserId")))
	id := memberText(event, "sourceId")
	if len(recipients) == 0 || id == "" {
		return nil
	}
	stage := cmp.Or(memberText(first, "name"), memberText(first, "id"), "Stage")
	intent := stageNotice(event, stage, "start-review", actor, "event-tournament-start-review", "event-admins", recipients, "Tournament needs start review", "Finalize members and start "+stage+" when ready.", nil)
	_, err := outbox.Enqueue(ctx, intent)
	return err
}

func stageNotice(event bson.M, stage, action, actor, kind, scope string, recipients []string, title, body string, extra map[string]string) notify.NotificationIntent {
	const logo = "/assets/logo/heart.webp"
	id := memberText(event, "sourceId")
	payload := map[string]string{"eventId": id, "eventTitle": memberText(event, "title"), "stageTitle": stage, "stageAction": action}
	for k, v := range extra {
		if k != "" && v != "" {
			payload[k] = v
		}
	}
	tag := kind + "-" + id
	if rev := payload["stageResultRevision"]; rev != "" {
		tag += "-r" + rev
	}
	return notify.NotificationIntent{Type: kind, EntityType: "event", EntityID: id, RecipientScope: scope, RecipientUserIDs: recipients, Title: title, Body: body, ClickURL: "/game", IconURL: cmp.Or(memberText(event, "imageUrl"), logo), BadgeURL: logo, Tag: tag, Payload: payload, CreatedUser: actor}
}

func (s *EventSync) NotifyTicketing(ctx context.Context, outbox notify.NotificationDelivery, snapshot bson.M) error {
	if !s.TicketingEnabled() {
		return nil
	}
	users, _ := snapshot["acceptedMemberUserIds"].([]string)
	recipients := []string{}
	for _, uid := range users {
		if uid != memberText(s.Event, "creatorUserId") {
			recipients = append(recipients, uid)
		}
	}
	if len(recipients) == 0 {
		return nil
	}
	title := cmp.Or(memberText(s.Event, "title"), "Event")
	const badge = "/assets/logo/heart.webp"
	_, err := outbox.Enqueue(ctx, notify.NotificationIntent{
		Type: "event-ticketing-enabled", EntityType: "event", EntityID: s.ID, RecipientScope: "accepted-participants", RecipientUserIDs: recipients,
		Title: "Your event ticket is ready", Body: "Ticketing is now enabled for " + title + ". Open Tickets to view your entry code.",
		ClickURL: "/game", IconURL: cmp.Or(memberText(s.Event, "imageUrl"), badge), BadgeURL: badge, Tag: "event-ticketing-enabled-" + s.ID,
		Payload: map[string]string{"eventId": s.ID, "eventTitle": title, "eventScope": "tickets", "ticketing": "enabled"}, CreatedUser: s.Actor})
	return err
}
