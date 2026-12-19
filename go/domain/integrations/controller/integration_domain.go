package controller

import (
	"encoding/json"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	"github.com/fssrepository/myscoutee-base/server/go/domain/integrations/config"
	base "github.com/fssrepository/myscoutee-base/server/go/domain/integrations/controller"
	campaigns "github.com/fssrepository/myscoutee-server/go/domain/campaigns/service"
	cases "github.com/fssrepository/myscoutee-server/go/domain/community/controller"
	"github.com/fssrepository/myscoutee-server/go/domain/community/dto"
	community "github.com/fssrepository/myscoutee-server/go/domain/community/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"net/http"
	"slices"
)

func RegisterDomain(bind base.Bind, state chat.ChatState) {
	bind("PUT /integrations/v1/campaigns/{id}", writeCampaign)
	bind("POST /integrations/v1/campaigns/{id}/action", writeCampaign)
	for _, resource := range []string{"cases", "announcements", "scheduled-tasks", "services"} {
		handler := writeCommunity(state, resource)
		if resource != "services" {
			bind("POST /integrations/v1/"+resource, handler)
		}
		bind("POST /integrations/v1/"+resource+"/{id}/action", handler)
	}
}

// Integration clients receive only the confirmation fields, even for an authenticated write.
func receipt(item bson.M, status int) (bson.M, int) {
	if status != 200 {
		return nil, status
	}
	return bson.M{"id": item["id"], "status": item["status"], "version": item["version"]}, 200
}

var publicationActions = []string{"publish", "unpublish", "trash", "restore"}

func writeCampaign(c *config.Client, r *http.Request) (bson.M, int) {
	if c.Admin || c.Operator {
		return nil, 403
	}
	ctx, db, id := r.Context(), c.Accounts.DB, r.PathValue("id")
	viewer, status := campaigns.Actor(ctx, db, c.Profile)
	if status != 200 {
		return nil, status
	}
	if r.Method == http.MethodPut {
		var req campaigns.SaveRequest
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			return nil, 400
		}
		req.ID = &id
		return receipt(campaigns.Save(ctx, db, viewer, req))
	}
	var cmd struct{ Action string }
	if json.NewDecoder(r.Body).Decode(&cmd) != nil || !slices.Contains(publicationActions, cmd.Action) {
		return nil, 400
	}
	return receipt(campaigns.Action(ctx, db, viewer, id, cmd.Action))
}

var caseActions = []string{"invite-members", "remove-member", "invite-chat", "save-board-task", "delete-board-task", "start", "complete", "cancel", "trash", "reopen", "invite-provider"}

func writeCase(c *config.Client, r *http.Request, actor string, state chat.ChatState) (bson.M, int) {
	ctx, db, id := r.Context(), c.Accounts.DB, r.PathValue("id")
	var change *community.CaseChange
	var status int
	if id == "" {
		var req community.SaveCaseRequest
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			return nil, 400
		}
		change, status = community.SaveCase(ctx, db, actor, req)
	} else {
		var cmd dto.CaseCommand
		if json.NewDecoder(r.Body).Decode(&cmd) != nil || !slices.Contains(caseActions, cmd.Action) {
			return nil, 400
		}
		allowed := dto.CaseCommand{Action: cmd.Action, Version: cmd.Version, MemberAccountIDs: cmd.MemberAccountIDs, ProviderAccountID: cmd.ProviderAccountID, ServiceID: cmd.ServiceID, TaskID: cmd.TaskID, Task: cmd.Task}
		change, status = community.CaseAction(ctx, db, actor, id, allowed)
	}
	if status != 200 {
		return nil, status
	}
	if !cases.PublishCase(r, c.Accounts, c.Profile, state, actor, change) {
		return nil, 503
	}
	if id == "" {
		id = change.Conversation.ID
	}
	return bson.M{"id": id, "status": change.Record["status"], "version": change.Record["version"]}, 200
}
func writeCommunity(state chat.ChatState, resource string) base.ClientHandler {
	return func(c *config.Client, r *http.Request) (bson.M, int) {
		actor, status := integrationCommunity(c, r)
		if status != 0 {
			return nil, status
		}
		if resource == "cases" {
			return writeCase(c, r, actor, state)
		}
		outbox := c.Accounts.Roles().Outbox
		outbox.Group = groups.BaseIDs[1]
		ctx, db, id := r.Context(), c.Accounts.DB, r.PathValue("id")
		if id == "" {
			switch resource {
			case "scheduled-tasks":
				var req community.SaveTaskRequest
				if json.NewDecoder(r.Body).Decode(&req) != nil {
					return nil, 400
				}
				return receipt(community.SaveTask(ctx, db, actor, req))
			case "announcements":
				var req community.SaveAnnouncementRequest
				if json.NewDecoder(r.Body).Decode(&req) != nil {
					return nil, 400
				}
				return receipt(community.SaveAnnouncement(ctx, db, actor, c.OwnerUserID, req, outbox))
			}
		}
		var cmd struct{ Action string }
		if json.NewDecoder(r.Body).Decode(&cmd) != nil {
			return nil, 400
		}
		switch resource {
		case "scheduled-tasks":
			if !slices.Contains([]string{"pause", "resume", "trash", "restore"}, cmd.Action) {
				return nil, 400
			}
			return receipt(community.TaskAction(ctx, db, actor, id, cmd.Action))
		case "announcements":
			if cmd.Action != "close" && !slices.Contains(publicationActions, cmd.Action) {
				return nil, 400
			}
			return receipt(community.AnnouncementAction(ctx, db, actor, id, community.AnnouncementCommand{Action: cmd.Action}, outbox))
		case "services":
			if !slices.Contains(publicationActions, cmd.Action) {
				return nil, 400
			}
			item, status := community.OfferingAction(ctx, db, actor, id, cmd.Action)
			if status != 200 {
				return nil, status
			}
			s, ok := item["service"].(dto.ServiceOffering)
			if !ok {
				return nil, 503
			}
			return bson.M{"id": s.ID, "status": s.Status, "version": s.Version}, 200
		}
		return nil, 400
	}
}
