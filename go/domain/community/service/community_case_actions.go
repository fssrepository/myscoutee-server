package service

import (
	"context"
	"encoding/json"
	"fmt"
	"maps"
	"slices"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	"github.com/fssrepository/myscoutee-server/go/domain/community/dto"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func transition(status, action string) string {
	switch action {
	case "start":
		if status == "open" {
			return "in-progress"
		}
	case "complete", "cancel":
		if status == "open" || status == "in-progress" {
			if action == "complete" {
				return "completed"
			}
			return "cancelled"
		}
	case "trash":
		if status != "trash" {
			return "trash"
		}
	case "reopen":
		if status == "completed" || status == "cancelled" || status == "trash" {
			return "open"
		}
	}
	return ""
}
func appendMember(ids []string, id string) []string {
	if !slices.Contains(ids, id) {
		return append(ids, id)
	}
	return ids
}
func caseArray(ids []string) bson.A {
	out := make(bson.A, len(ids))
	for i, id := range ids {
		out[i] = id
	}
	return out
}
func CaseAction(ctx context.Context, db *mongo.Database, actor, id string, cmd dto.CaseCommand) (*CaseChange, int) {
	old, code := visibleCase(ctx, db, actor, id)
	if code != 200 {
		return nil, code
	}
	action := cmd.Action
	if (action == "save-board-task" || action == "edit-offer") && !sameVersion(old, cmd.Version) {
		return nil, 409
	}
	c := caseConversation(old)
	manager := c.Owner == actor
	row := maps.Clone(old)
	states, _ := row["memberStates"].(bson.M)
	states = maps.Clone(states)
	if states == nil {
		states = bson.M{}
	}
	participants := slices.Clone(c.Participants)
	status := text(row, "status")
	current, _ := c.membership(actor)
	noChange := &CaseChange{Record: old}
	switch action {
	case "take-over":
		if row["ownerAccountId"] != nil || status == "trash" || (current != "invited" && current != "accepted") {
			return nil, 403
		}
		row["ownerAccountId"] = actor
		states[actor] = "accepted"
	case "join", "decline", "leave":
		if status == "trash" || current == "" || current == "removed" {
			return nil, 403
		}
		if action == "decline" && current != "invited" || action == "leave" && current != "accepted" {
			return nil, 409
		}
		next := map[string]string{"join": "accepted", "decline": "declined", "leave": "left"}[action]
		if next == current {
			return noChange, 200
		}
		states[actor] = next
		if action == "leave" && manager {
			row["ownerAccountId"] = nil
		}
		if !slices.ContainsFunc(participants, func(id string) bool {
			s, _ := c.membership(id)
			if id == actor {
				s = next
			}
			return s == "accepted" || s == "invited"
		}) {
			status = "trash"
		}
		for _, s := range caseDocuments(row, "support") {
			if s["accountId"] == actor {
				s["status"] = "declined"
				if next == "accepted" {
					s["status"] = "accepted"
				}
			}
		}
	case "invite-members", "remove-member", "invite-chat":
		if !manager || status == "trash" || len(cmd.MemberAccountIDs) == 0 || len(cmd.MemberAccountIDs) > 100 {
			return nil, 403
		}
		seen := map[string]bool{}
		for _, member := range cmd.MemberAccountIDs {
			if seen[member] {
				continue
			}
			seen[member] = true
			switch action {
			case "invite-members":
				if _, _, _, s := repository.Workspace(ctx, db, member, groups.BaseIDs[1]); s != 0 {
					return nil, s
				}
				if s, _ := c.membership(member); s != "accepted" {
					states[member] = "invited"
				}
				participants = appendMember(participants, member)
			case "remove-member":
				if member == actor || !slices.Contains(participants, member) {
					return nil, 400
				}
				states[member] = "removed"
				participants = slices.DeleteFunc(participants, func(id string) bool { return id == member })
			case "invite-chat":
				if !slices.Contains(participants, member) {
					return nil, 403
				}
				c.Chat = appendMember(c.Chat, member)
			}
		}
		row["chatAccountIds"] = caseArray(c.Chat)
	case "start", "complete", "cancel", "trash", "reopen":
		if !manager {
			return nil, 403
		}
		status = transition(status, action)
		if status == "" {
			return nil, 409
		}
	case "recommend", "invite-provider":
		if cmd.ProviderAccountID == nil || status == "trash" {
			return nil, 400
		}
		provider := *cmd.ProviderAccountID
		if s := checkProvider(ctx, db, provider, cmd.ServiceID); s != 200 {
			return nil, s
		}
		var service any
		if cmd.ServiceID != nil {
			service = *cmd.ServiceID
		}
		if action == "recommend" {
			if current != "accepted" && !manager {
				return nil, 403
			}
			recs := bson.A{}
			for _, r := range caseDocuments(row, "recommendations") {
				if r["accountId"] != actor || r["providerAccountId"] != provider {
					recs = append(recs, r)
				}
			}
			row["recommendations"] = append(recs, bson.M{"accountId": actor, "providerAccountId": provider, "serviceId": service})
		} else {
			if !manager {
				return nil, 403
			}
			support := bson.A{}
			for _, s := range caseDocuments(row, "support") {
				if s["accountId"] != provider {
					support = append(support, s)
				} else if s["serviceId"] == service && s["status"] != "declined" {
					return noChange, 200
				}
			}
			next := "invited"
			if s, _ := c.membership(provider); s == "accepted" {
				next = "accepted"
			}
			row["support"] = append(support, bson.M{"accountId": provider, "serviceId": service, "status": next})
			participants = appendMember(participants, provider)
			states[provider] = next
		}
	case "offer", "edit-offer", "accept-offer", "reject-offer", "pending-offer":
		if code := applyOffer(row, actor, cmd, c); code != 200 {
			return nil, code
		}
	case "save-board-task", "delete-board-task":
		if code := applyBoard(row, actor, cmd, c); code != 200 {
			return nil, code
		}
	case "accept-invite", "decline-invite":
		var own bson.M
		support := bson.A{}
		for _, s := range caseDocuments(row, "support") {
			if own == nil && s["accountId"] == actor && s["status"] == "invited" {
				own = s
			} else {
				support = append(support, s)
			}
		}
		if own == nil {
			return nil, 403
		}
		next := "declined"
		if action == "accept-invite" {
			next = "accepted"
		}
		own["status"] = next
		row["support"] = append(support, own)
		states[actor] = next
	default:
		return nil, 400
	}
	attention := bson.A{}
	for _, member := range participants {
		if member == actor {
			continue
		}
		s, ok := states[member].(string)
		if !ok {
			s, _ = c.membership(member)
		}
		if s != "removed" && s != "left" && s != "declined" {
			attention = append(attention, member)
		}
	}
	row["attentionAccountIds"] = attention
	row["memberStates"] = states
	row["participantAccountIds"] = caseArray(participants)
	row["status"] = status
	row["updatedAtIso"] = util.ISO(time.Now().UTC())
	a := audience{id: text(row, "communityId"), admins: []string{}}
	if state, ok := old["counterState"].(bson.M); ok {
		a.admins = accounts.ProfileStrings(state["admins"])
	} else {
		var err error
		a, err = loadAudience(ctx, db, a.id)
		if err != nil {
			return nil, 503
		}
	}
	if action == "leave" && manager {
		action = "owner-left"
	} else {
		switch action {
		case "join", "decline", "leave", "invite-members", "remove-member", "invite-chat", "save-board-task", "delete-board-task", "edit-offer", "pending-offer":
			action = "updated"
		}
	}
	return persistCase(ctx, db, row, old, a, action)
}
func checkProvider(ctx context.Context, db *mongo.Database, provider string, service *string) int {
	if _, _, _, status := repository.Workspace(ctx, db, provider, groups.BaseIDs[1]); status != 0 {
		return status
	}
	if service == nil {
		return 200
	}
	row, err := store.One[bson.M](db.Collection("serviceOfferings").FindOne(ctx, bson.M{"_id": store.MongoID(*service)}))
	if err != nil {
		return 503
	}
	if row == nil {
		return 404
	}
	o := *row
	if o["baseGroupId"] != groups.BaseIDs[1] || o["status"] != "published" || o["ownerAccountId"] != provider && !slices.Contains(accounts.ProfileStrings(o["staffAccountIds"]), provider) {
		return 400
	}
	return 200
}

func (change *CaseChange) Snapshot() (string, string, error) {
	row := change.Record
	snapshot := caseFields(row, "id baseGroupId communityId ownerAccountId title description caseType status audienceAll audienceAccountIds participantAccountIds attentionAccountIds scheduledTaskId dueAtIso createdAtIso updatedAtIso version memberStates chatAccountIds counterState")
	snapshot["support"] = caseValues(row, "support", "accountId serviceId status")
	snapshot["recommendations"] = caseValues(row, "recommendations", "accountId providerAccountId serviceId")
	snapshot["offers"] = caseOffers(row)
	snapshot["boardTasks"] = caseTasks(row)
	data, err := json.Marshal(snapshot)
	return fmt.Sprintf("%s:%v", change.Conversation.ID, row["version"]), string(data), err
}
