package service

import (
	"context"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"

	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
)

func MemberJoined(ctx context.Context, p notify.RolePublisher, member bson.M) error {
	value := func(k string) string { s, _ := member[k].(string); return strings.TrimSpace(s) }
	if member["operator"] == true || p.Settings.IsAdminEmail(value("email")) || value("workspaceGroupId") != "" || value("accountUserId") != "" {
		return nil
	}
	return p.Publish(ctx, notify.RoleEvent{Kind: "node-member-joined", ID: value("userId"), Operators: true, Admins: true, Title: "New node member", Body: "A new member completed registration on this node.", AdminTarget: "stats"})
}

func ModerationSubmitted(ctx context.Context, p notify.RolePublisher, report bool, id string) error {
	e := notify.RoleEvent{Kind: "feedback-submitted", ID: id, Admins: true, Title: "New feedback", Body: "A member sent feedback.", AdminTarget: "feedback"}
	if report {
		e.Kind, e.Title, e.Body, e.AdminTarget = "report-submitted", "New report", "A report is waiting for review.", "reports"
	}
	return p.Publish(ctx, e)
}
