package service

import (
	"cmp"
	"context"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"slices"
	"strings"
)

func responsibleUsers(ctx context.Context, db *mongo.Database, asset bson.M) ([]string, error) {
	var ids []string
	if text(asset, "ownerReleasedAtIso") == "" {
		ids = append(ids, text(asset, "ownerUserId"))
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("activityMembers"), bson.M{"ownerType": "asset", "ownerId": text(asset, "assetId"), "role": bson.M{"$in": bson.A{"Manager", "Admin"}}, "status": "accepted"}, options.Find().SetProjection(bson.M{"userId": 1}))
	if err != nil {
		return nil, err
	}
	for _, m := range rows {
		ids = append(ids, text(m, "userId"))
	}
	return util.DistinctIDs(ids), nil
}

func requestKey(req bson.M) string {
	if id := requestID(req); id != "" {
		return id
	}
	event, stage := bookingScope(req)
	return strings.Join([]string{requestKind(text(req, "requestKind")), text(req, "userId"), event, stage}, ":")
}

func assetMemberNotice(asset, req bson.M, actor, kind, scope, action string, recipients []string, title, body string) notify.NotificationIntent {
	const logo = "/assets/logo/heart.webp"
	id, uid, rid := text(asset, "assetId"), text(req, "userId"), requestKey(req)
	event, stage := bookingScope(req)
	payload := map[string]string{"assetId": id, "assetTitle": cmp.Or(text(asset, "title"), "This asset"), "eventId": event, "subEventId": stage, "requestId": rid, "requestKind": requestKind(text(req, "requestKind")), "memberUserId": uid, "memberName": cmp.Or(text(req, "name"), uid), "membershipAction": action, "senderUserId": actor, "notification_tone": "accent"}
	if action == "requested" || action == "invited" {
		payload["notification_status_badge_fallback"], payload["notification_status_badge_tone"] = "Pending", "accent"
		if at := text(req, "requestedAtIso"); at != "" {
			payload["requestedAtIso"] = at
		}
	}
	if kind == "asset-invitation-accepted" {
		payload["acceptedAtIso"] = text(asset, "updatedDate")
	}
	return notify.NotificationIntent{Type: kind, EntityType: "asset", EntityID: id, RecipientScope: scope, RecipientUserIDs: recipients, Title: title, Body: body, ClickURL: "/game", IconURL: cmp.Or(text(asset, "imageUrl"), logo), BadgeURL: logo, Tag: kind + "-" + id + "-" + rid, Payload: payload, CreatedUser: actor}
}

func assetMemberNotices(before, after bson.M, event, stage, actor string, managers []string) []notify.NotificationIntent {
	var notices []notify.NotificationIntent
	previous := map[string]bson.M{}
	current := map[string]bson.M{}
	participants := slices.Clone(managers)
	for _, req := range assetRequests(before) {
		if deletedRequest(req) {
			continue
		}
		previous[requestKey(req)] = req
		if text(req, "status") == "accepted" {
			participants = append(participants, text(req, "userId"))
		}
	}
	title := cmp.Or(text(after, "title"), "This asset")
	for _, req := range assetRequests(after) {
		if deletedRequest(req) {
			continue
		}
		key, uid := requestKey(req), text(req, "userId")
		current[key] = req
		if uid == "" || text(req, "requestKind") == "manual" {
			continue
		}
		old := previous[key]
		name := cmp.Or(text(req, "name"), uid)
		invite := text(req, "requestKind") == "invite"
		if text(req, "status") == "accepted" {
			if old != nil && text(old, "status") != "accepted" && uid == actor && invite {
				notices = append(notices, assetMemberNotice(after, req, actor, "asset-invitation-accepted", "asset-responsible-users", "accepted", managers, "Asset invitation accepted", name+" accepted the invitation to use "+title+"."))
			}
			continue
		}
		root, sub := bookingScope(req)
		if root == "" || sub == "" || event != "" && (root != event || sub != stage) || old != nil && text(old, "status") != "accepted" {
			continue
		}
		if invite {
			notices = append(notices, assetMemberNotice(after, req, actor, "asset-member-invite", "asset-invitee", "invited", []string{uid}, title, "Asset invitation"))
		} else {
			recipients := slices.DeleteFunc(slices.Clone(managers), func(id string) bool { return id == uid })
			notices = append(notices, assetMemberNotice(after, req, actor, "asset-admin-join-request", "asset-responsible-users", "requested", recipients, title, name+" requested access · "+title))
		}
	}
	title = cmp.Or(text(before, "title"), "This asset")
	for _, old := range assetRequests(before) {
		key, uid := requestID(old), text(old, "userId")
		if key == "" || uid == "" || deletedRequest(old) || text(old, "requestKind") == "manual" {
			continue
		}
		accepted, invite := text(old, "status") == "accepted", text(old, "requestKind") == "invite"
		if next := current[key]; next != nil {
			if !accepted && text(next, "status") == "accepted" && uid != actor {
				notices = append(notices, assetMemberNotice(after, next, actor, "asset-member-request-accepted", "asset-member", "accepted", []string{uid}, "Borrow accepted", cmp.Or(text(after, "title"), "This asset")))
			}
			continue
		}
		name := cmp.Or(text(old, "name"), uid)
		if uid == actor {
			if accepted {
				notices = append(notices, assetMemberNotice(before, old, actor, "asset-member-left", "asset-members", "left", participants, "Asset member left", name+" left "+title+"."))
			} else if invite {
				notices = append(notices, assetMemberNotice(before, old, actor, "asset-invitation-declined", "asset-responsible-users", "declined", managers, "Asset invitation declined", name+" declined the invitation to use "+title+"."))
			}
			continue
		}
		kind, action, heading, body := "asset-member-removed", "removed", "Asset membership removed", "You were removed from "+title+"."
		if !accepted {
			heading = "Asset request updated"
			if invite {
				kind, action, body = "asset-member-invitation-withdrawn", "invitation-withdrawn", "Your invitation to use "+title+" was withdrawn."
			} else {
				kind, action, body = "asset-member-request-declined", "declined", "Your request to use "+title+" was declined."
			}
		}
		notices = append(notices, assetMemberNotice(before, old, actor, kind, "asset-member", action, []string{uid}, heading, body))
	}
	return notices
}

func (c *ScopedAssetChange) Notify(ctx context.Context, db *mongo.Database, event, stage, actor string, outbox notify.NotificationDelivery) error {
	managers, err := responsibleUsers(ctx, db, c.After)
	if err != nil {
		return err
	}
	notices := assetMemberNotices(c.Before, c.After, event, stage, actor, managers)
	return deliverMemberNotices(ctx, db, outbox, actor, notices)
}
func deliverMemberNotices(ctx context.Context, db *mongo.Database, outbox notify.NotificationDelivery, actor string, notices []notify.NotificationIntent) error {
	ids := []string{}
	for _, n := range notices {
		ids = append(ids, n.RecipientUserIDs...)
	}
	if len(ids) == 0 {
		return nil
	}
	rows, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": util.DistinctIDs(ids)}}, options.Find().SetProjection(bson.M{"userId": 1, "status": 1, "profileStatus": 1}))
	if err != nil {
		return err
	}
	active := map[string]bool{}
	for _, r := range rows {
		uid := text(r, "userId")
		active[uid] = uid != actor && assetUserActive(r)
	}
	for _, n := range notices {
		n.RecipientUserIDs = slices.DeleteFunc(util.DistinctIDs(n.RecipientUserIDs), func(id string) bool { return !active[id] })
		if len(n.RecipientUserIDs) > 0 {
			if _, err := outbox.Enqueue(ctx, n); err != nil {
				return err
			}
		}
	}
	return nil
}

func notifyAssetManager(ctx context.Context, db *mongo.Database, asset bson.M, actor, target, name string, revoke bool, audience *assetAudience, outbox notify.NotificationDelivery) error {
	ids, err := responsibleUsers(ctx, db, asset)
	if err != nil {
		return err
	}
	recipients := []string{target}
	for _, uid := range ids {
		if uid != actor && assetUserActive(audience.users[uid]) {
			recipients = append(recipients, uid)
		}
	}
	id, title := text(asset, "assetId"), cmp.Or(text(asset, "title"), "This asset")
	kind, change := "asset-manager-promoted", " can now help manage "
	if revoke {
		kind, change = "asset-manager-revoked", " is no longer a manager of "
	}
	const logo = "/assets/logo/heart.webp"
	_, err = outbox.Enqueue(ctx, notify.NotificationIntent{
		Type: kind, EntityType: "asset", EntityID: id, RecipientScope: "asset-active-managers", RecipientUserIDs: util.DistinctIDs(recipients),
		Title: "Asset manager updated", Body: cmp.Or(name, "A member") + change + title + ".", ClickURL: "/game", IconURL: cmp.Or(text(asset, "imageUrl"), logo), BadgeURL: logo,
		Tag: kind + "-" + id + "-" + target, CreatedUser: actor, Payload: map[string]string{"assetId": id, "assetTitle": title, "memberUserId": target, "targetUserId": target, "actorUserId": actor},
	})
	return err
}

func assignmentNotices(ctx context.Context, db *mongo.Database, outbox notify.NotificationDelivery, asset bson.M, event, stage, previous, successor, payment string) error {
	id, title := text(asset, "assetId"), cmp.Or(text(asset, "title"), "This asset")
	const logo = "/assets/logo/heart.webp"
	icon := cmp.Or(text(asset, "imageUrl"), logo)
	actor := cmp.Or(successor, previous)
	notices := []notify.NotificationIntent{}
	var recipients []string
	for _, req := range assetRequests(asset) {
		uid := text(req, "userId")
		if scopedBorrower(req, event, stage) && uid != actor && uid != previous {
			recipients = append(recipients, uid)
		}
	}
	if len(recipients) > 0 {
		payload := map[string]string{"assetId": id, "assetTitle": title, "ownerId": event, "eventId": event, "subEventId": stage, "resourceType": text(asset, "type"), "previousManagerUserId": previous}
		action, heading, body := "takeover-required", "notification.asset.takeover.required.title", "notification.asset.takeover.required.message"
		if successor == "" {
			payload["notification_tone"], payload["notification_title_key"], payload["notification_message_key"] = "warning", heading, body
		} else {
			profiles, err := requestProfiles(ctx, db, []string{actor})
			if err != nil {
				return err
			}
			action, heading, body = "taken-over", "Asset manager changed", cmp.Or(text(profiles[actor], "name"), "A member")+" took over "+title+"."
			payload["managerUserId"], payload["notification_tone"] = actor, "accent"
		}
		payload["membershipAction"] = action
		kind := "asset-assignment-" + action
		notices = append(notices, notify.NotificationIntent{Type: kind, EntityType: "asset", EntityID: id, RecipientScope: "asset-scoped-members", RecipientUserIDs: recipients, Title: heading, Body: body, ClickURL: "/game", IconURL: icon, BadgeURL: logo, Tag: kind + "-" + id + "-" + event + "-" + stage, Payload: payload, CreatedUser: actor})
	}
	if payment != "" {
		payload := map[string]string{"paymentId": payment, "sourceId": id, "assetId": id, "assetTitle": title, "eventId": event, "subEventId": stage, "refundRequestStatus": "approved", "refundStatus": "full", "paymentStatus": "refunded", "refundReason": "asset-manager-takeover", "notification_title_key": "notification.kind.payment-refund-approved.title", "notification_message_key": "notification.payment.refund.takeover.message", "notification_tone": "accent"}
		notices = append(notices, notify.NotificationIntent{Type: "payment-refund-approved", EntityType: "payment", EntityID: payment, RecipientScope: "app-admin-payment-participant", RecipientUserIDs: []string{previous}, Title: "Payment refunded", Body: "Your payment for " + title + " was refunded because the Asset was taken over.", ClickURL: "/game", IconURL: icon, BadgeURL: logo, Tag: "payment-refund-approved-" + payment, Payload: payload})
	}
	return deliverMemberNotices(ctx, db, outbox, actor, notices)
}
