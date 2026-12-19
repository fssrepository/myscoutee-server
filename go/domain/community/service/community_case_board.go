package service

import (
	"slices"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/community/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func applyBoard(row bson.M, actor string, cmd dto.CaseCommand, c CaseConversation) int {
	if actor != c.Owner {
		return 403
	}
	tasks := caseDocuments(row, "boardTasks")
	if cmd.Action == "delete-board-task" {
		for _, task := range tasks {
			if documentID(task) == cmd.TaskID {
				task["status"] = "deleted"
				return 200
			}
		}
		return 404
	}
	if row["status"] != "open" && row["status"] != "in-progress" {
		return 409
	}
	t := cmd.Task
	if t == nil || strings.TrimSpace(t.ID) == "" || util.Length(t.ID) > 100 || strings.TrimSpace(t.Title) == "" || util.Length(t.Title) > 120 ||
		t.Description == nil || util.Length(*t.Description) > 4000 || !slices.Contains([]string{"todo", "in-progress", "done", "deleted"}, t.Status) ||
		t.AssigneeAccountIDs == nil || t.DependsOnIDs == nil || len(t.AssigneeAccountIDs) > 100 || len(t.DependsOnIDs) > 200 || len(t.OfferIDs) > 100 {
		return 400
	}
	accepted := map[string]bool{}
	for _, offer := range caseDocuments(row, "offers") {
		if offer["status"] == "accepted" {
			accepted[documentID(offer)] = true
		}
	}
	for _, id := range t.OfferIDs {
		if !accepted[id] {
			return 400
		}
		delete(accepted, id)
	}
	var old bson.M
	next := bson.A{}
	for _, task := range tasks {
		if documentID(task) == t.ID {
			old = task
		} else {
			next = append(next, task)
		}
	}
	prior := accounts.ProfileStrings(old["assigneeAccountIds"])
	for _, id := range t.AssigneeAccountIDs {
		if status, _ := c.membership(id); status != "accepted" && !slices.Contains(prior, id) {
			return 400
		}
	}
	var start *time.Time
	if t.StartAtIso != nil {
		start = util.ParseExactInstant(*t.StartAtIso)
		if start == nil {
			return 400
		}
	}
	if t.EndAtIso != nil {
		end := util.ParseExactInstant(*t.EndAtIso)
		if start == nil || end == nil || !end.After(*start) {
			return 400
		}
	}
	next = append(next, bson.M{"_id": t.ID, "title": t.Title, "description": *t.Description, "status": t.Status, "assigneeAccountIds": caseArray(t.AssigneeAccountIDs),
		"dependsOnIds": caseArray(t.DependsOnIDs), "offerIds": caseArray(t.OfferIDs), "startAtIso": t.StartAtIso, "endAtIso": t.EndAtIso})
	if !validTaskGraph(next) {
		return 400
	}
	row["boardTasks"] = next
	return 200
}

func validTaskGraph(tasks bson.A) bool {
	if len(tasks) > 200 {
		return false
	}
	dependencies := map[string][]string{}
	for _, value := range tasks {
		t := value.(bson.M)
		id := documentID(t)
		if _, ok := dependencies[id]; ok {
			return false
		}
		values, _ := t["dependsOnIds"].(bson.A)
		dependencies[id] = []string{}
		for _, value := range values {
			link, ok := value.(string)
			if !ok {
				return false
			}
			dependencies[id] = append(dependencies[id], link)
		}
	}
	visiting, done := map[string]bool{}, map[string]bool{}
	var visit func(string) bool
	visit = func(id string) bool {
		if done[id] {
			return true
		}
		deps, ok := dependencies[id]
		if !ok || visiting[id] {
			return false
		}
		visiting[id] = true
		for _, dep := range deps {
			if !visit(dep) {
				return false
			}
		}
		done[id] = true
		return true
	}
	for id := range dependencies {
		if !visit(id) {
			return false
		}
	}
	return true
}
