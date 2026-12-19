package api

import (
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func FollowingBoundary(event bson.M, viewer string, friends map[string]bool, now time.Time) *time.Time {
	creator, _ := event["creatorUserId"].(string)
	parent, _ := event["parentEventId"].(string)
	source, _ := event["sourceId"].(string)
	kind, _ := event["eventType"].(string)
	if event["status"] != "A" || event["generated"] == true || strings.EqualFold(kind, "tournament-room") || strings.TrimSpace(parent) != "" || strings.TrimSpace(source) == "" || creator == viewer || event["visibility"] == "Invitation only" || event["visibility"] == "Friends only" && !friends[creator] {
		return nil
	}
	end, _ := event["endAtIso"].(string)
	if strings.TrimSpace(end) == "" {
		end, _ = event["startAtIso"].(string)
	}
	if t := util.ParseExactInstant(end); t != nil && t.After(now) {
		return t
	}
	return nil
}
