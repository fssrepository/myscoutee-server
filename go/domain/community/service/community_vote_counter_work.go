package service

import (
	"context"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func (a audience) voteContribution(ctx context.Context, db *mongo.Database, row bson.M) (contribution, error) {
	status := text(row, "status")
	c := contribution{visible: map[string]bool{}, eligible: map[string]bool{}, workspace: &a.id, bucket: "announcement_" + status + "_notices"}
	if row["voting"] == true {
		c.bucket = "announcement_" + status + "_votes"
	}
	deadline := util.ParseExactInstant(text(row, "deadlineIso"))
	open := row["voting"] == true && status == "published" && row["closedAtIso"] == nil && deadline != nil && deadline.After(time.Now())
	voted := map[string]bool{}
	ballots, _ := row["ballots"].(bson.A)
	for _, v := range ballots {
		b, _ := v.(bson.M)
		voted[text(b, "voterAccountId")] = true
	}
	ids := []string{}
	eligible := map[string]bool{}
	for _, m := range a.accepted {
		uid := text(m, "userId")
		if status == "published" || m["role"] == "Admin" {
			ids = append(ids, uid)
		}
		if open && m["votingEligible"] == true && !voted[uid] {
			eligible[uid] = true
		}
	}
	if len(ids) == 0 {
		return c, nil
	}
	users, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"workspaceGroupId": a.id, "accountUserId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"userId": 1, "accountUserId": 1}))
	if err != nil {
		return c, err
	}
	for _, u := range users {
		uid := text(u, "userId")
		c.visible[uid] = true
		if eligible[text(u, "accountUserId")] {
			c.eligible[uid] = true
			c.expires = row["deadlineIso"]
		}
	}
	return c, nil
}
