package service

import (
	"context"
	"errors"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf16"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/api"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/dto"
	repo "github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func ChangeChatAccess(ctx context.Context, box jobs.Outbox, actor, target string, cmd dto.ContactChatAccessCommand) int {
	if actor == "" || actor == "anonymousUser" {
		return 401
	}
	target = strings.TrimSpace(target)
	users, err := contactUsers(ctx, box.DB, []string{actor, target})
	if err != nil {
		return 503
	}
	owner, peer := users[actor], users[target]
	if target == actor || !availablePeer(owner, peer) {
		return 404
	}
	id := chat.PairID(actor, target)
	pending, err := repo.PendingContacts(ctx, box.DB, id)
	if err != nil {
		return 503
	}
	for _, op := range pending {
		if status := processContact(ctx, box, op); status != 200 {
			return status
		}
	}
	current, err := (chat.Permissions{DB: box.DB}).ByID(ctx, id)
	if err != nil {
		return 503
	}
	draft := api.Change{ID: id, LeftUserID: actor, RightUserID: target}
	if slices.Compare(utf16.Encode([]rune(actor)), utf16.Encode([]rune(target))) > 0 {
		draft.LeftUserID, draft.RightUserID = target, actor
	}
	if current != nil {
		draft.Version = current.Version
	}
	now := util.ISO(time.Now())
	action := strings.TrimSpace(cmd.Action)
	switch action {
	case "request":
		saved, err := repo.SavedContacts(ctx, box.DB, actor, []string{target})
		if err != nil {
			return 503
		}
		if !saved {
			return 403
		}
		if current != nil && current.Status != "rejected" {
			return 200
		}
		draft.RequestedBy, draft.Status, draft.RequestedAtISO = actor, "pending", now
	case "approve", "reject":
		if current == nil || current.RequestedBy == actor {
			return 403
		}
		draft.Status = "approved"
		if action == "reject" {
			draft.Status = "rejected"
		}
		if current.Status == draft.Status {
			return 200
		}
		if current.Status != "pending" || current.Version == nil || cmd.Version == nil || *current.Version != *cmd.Version {
			return 409
		}
		draft.RequestedBy, draft.RequestedAtISO, draft.DecidedAtISO = current.RequestedBy, current.RequestedAtISO, &now
	default:
		return 400
	}
	op, err := repo.AcceptContact(ctx, box.DB, actor, target, owner["workspaceGroupId"], draft, chatContact(peer, draft.RequestedAtISO, draft.DecidedAtISO))
	if errors.Is(err, repo.ErrContactConflict) || mongo.IsDuplicateKeyError(err) {
		return 409
	}
	if err != nil {
		return 503
	}
	return processContact(ctx, box, *op)
}

func processContact(ctx context.Context, box jobs.Outbox, candidate repo.ContactOperation) int {
	if candidate.State == "complete" {
		return 200
	}
	if candidate.State != "pending" {
		return 409
	}
	op, err := repo.ClaimContact(ctx, box.DB, candidate.ID)
	if err != nil || op == nil {
		return 503
	}
	if op.State == "complete" {
		return 200
	}
	status := applyContact(ctx, box, op)
	if op.Finish(ctx, box.DB, status) != nil {
		return 503
	}
	return status
}
func applyContact(ctx context.Context, box jobs.Outbox, op *repo.ContactOperation) int {
	if op.Receipt == nil {
		users, err := contactUsers(ctx, box.DB, []string{op.Actor, op.Target})
		if err != nil {
			return 503
		}
		owner, peer := users[op.Actor], users[op.Target]
		if !availablePeer(owner, peer) || !availablePeer(peer, owner) || owner["workspaceGroupId"] != op.Group() {
			return 503
		}
		change := op.Change
		change.ID = op.PairID
		saved, err := (chat.Permissions{DB: box.DB}).Save(ctx, change)
		if errors.Is(err, chat.ErrConflict) || mongo.IsDuplicateKeyError(err) {
			return 409
		}
		if err != nil {
			return 503
		}
		change.Version = saved.Version
		if err = op.Remember(ctx, box.DB, change); err != nil {
			return 503
		}
		op.Receipt = &change
	}
	receipt := op.Receipt
	if err := op.ApplyAccounts(ctx, box.DB, *receipt); err != nil {
		return 503
	}
	status := receipt.Status
	if status == "pending" {
		status = "requested"
	}
	kind := "contact-chat-" + status
	message := "notification.kind." + kind + ".message"
	box.Group = ""
	if op.Workspace != nil {
		box.Group = *op.Workspace
	}
	_, err := box.EnqueueOnce(ctx, "contact-access:"+op.ID, notify.NotificationIntent{
		Type: kind, EntityType: "contact", EntityID: op.PairID, RecipientScope: "users", RecipientUserIDs: []string{op.Target},
		Title: "MyScoutee", Body: message, ClickURL: "/game", IconURL: "/assets/logo/heart.webp", BadgeURL: "/assets/logo/heart.webp", Tag: kind + "-" + op.PairID, CreatedUser: op.Actor,
		Payload: map[string]string{"notification_message_key": message, "senderUserId": op.Actor, "contactUserId": op.Actor, "requestVersion": strconv.FormatInt(*receipt.Version, 10)},
	})
	if err != nil {
		return 503
	}
	return 200
}

func WatchContactAccess(stream *changes.Changes, box jobs.Outbox) {
	stream.Watch(changes.Subscription{Name: "contact-access", Collections: []string{repo.ContactOperations}, Fields: []string{"state", "nextAttemptAt", "leaseUntil"}, Run: func(ctx context.Context) (time.Time, error) {
		ops, err := repo.PendingContacts(ctx, box.DB, "")
		if err != nil {
			return time.Time{}, err
		}
		for _, op := range ops {
			processContact(ctx, box, op)
		}
		return repo.NextContact(ctx, box.DB)
	}})
}
