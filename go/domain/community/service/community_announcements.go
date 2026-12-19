package service

import (
	"context"
	media "github.com/fssrepository/myscoutee-server/go/domain/media/api"
	"slices"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

var announcementStates = []string{"published", "draft", "trash"}
var ballotChoices = []string{"yes", "no", "abstain"}

func announcementAudience(ctx context.Context, db *mongo.Database, actor, group string, adminOnly bool) (audience, int) {
	if slices.Contains(groups.BaseIDs, group) {
		return audience{}, 404
	}
	roster, err := loadAudience(ctx, db, group)
	if err != nil {
		return roster, 503
	}
	if !roster.active {
		return roster, 404
	}
	if adminOnly && !slices.Contains(roster.admins, actor) {
		return roster, 403
	}
	if !roster.member(actor) {
		return roster, 404
	}
	return roster, 200
}
func visibleAnnouncement(ctx context.Context, db *mongo.Database, actor, id string) (bson.M, audience, int) {
	found, err := store.One[bson.M](db.Collection(announcements).FindOne(ctx, bson.M{"_id": store.MongoID(id)}))
	if err != nil {
		return nil, audience{}, 503
	}
	if found == nil {
		return nil, audience{}, 404
	}
	row := *found
	roster, status := announcementAudience(ctx, db, actor, text(row, "communityId"), false)
	if status != 200 {
		return nil, roster, status
	}
	if row["status"] != "published" && !slices.Contains(roster.admins, actor) {
		return nil, roster, 404
	}
	return row, roster, 200
}

type announcementView struct {
	actor   string
	manager bool
	voters  map[string]bool
	counts  map[string]int
	votes   int
}

func announcementAccess(ctx context.Context, db *mongo.Database, actor string, roster audience) (announcementView, error) {
	view := announcementView{actor: actor, manager: slices.Contains(roster.admins, actor), voters: map[string]bool{}, counts: map[string]int{}}
	for _, m := range roster.accepted {
		if m["votingEligible"] == true {
			view.voters[text(m, "userId")] = true
		}
	}
	filter := bson.M{"workspaceGroupId": roster.id, "accountUserId": actor}
	user, err := store.One[bson.M](db.Collection("users").FindOne(ctx, filter, options.FindOne().SetProjection(bson.M{"menuCounters": 1})))
	var menu bson.M
	if user != nil {
		menu, _ = (*user)["menuCounters"].(bson.M)
	}
	for _, status := range announcementStates {
		for _, kind := range []string{"votes", "notices"} {
			key := "announcement_" + status + "_" + kind
			view.counts[key] = accounts.Count(menu[key])
		}
	}
	view.votes = accounts.Count(menu["votes"])
	return view, err
}
func (v announcementView) item(row bson.M) bson.M {
	out := caseFields(row, "id communityId authorAccountId title body status voting deadlineIso publishedAtIso createdAtIso updatedAtIso version")
	out["attachments"] = caseValues(row, "attachments", "name url mimeType sizeBytes")
	if files, ok := row["attachments"].([]media.DocumentAttachment); ok {
		out["attachments"] = files
	}
	results := map[string]int{}
	for _, choice := range ballotChoices {
		results[choice] = 0
	}
	ballots := caseDocuments(row, "ballots")
	additional := map[string]bool{}
	for _, b := range ballots {
		voter, choice := text(b, "voterAccountId"), text(b, "choice")
		if !v.voters[voter] {
			additional[voter] = true
		}
		if voter == v.actor && out["myBallot"] == nil {
			out["myBallot"] = choice
		}
		results[choice]++
	}
	if _, ok := out["myBallot"]; !ok {
		out["myBallot"] = nil
	}
	end := util.ParseExactInstant(text(row, "deadlineIso"))
	out["closed"] = row["closedAtIso"] != nil || row["voting"] == true && end != nil && !end.After(time.Now())
	out["canVote"], out["canManage"] = v.voters[v.actor], v.manager
	out["results"], out["eligibleMembers"], out["castVotes"] = results, len(v.voters)+len(additional), len(ballots)
	out["votesCount"], out["menuCounters"] = v.votes, v.counts
	return out
}
func announcementItem(ctx context.Context, db *mongo.Database, actor string, row bson.M, roster audience) (bson.M, int) {
	view, err := announcementAccess(ctx, db, actor, roster)
	if err != nil {
		return nil, 503
	}
	return view.item(row), 200
}
func AnnouncementDetail(ctx context.Context, db *mongo.Database, actor, id string) (bson.M, int) {
	row, roster, status := visibleAnnouncement(ctx, db, actor, id)
	if status != 200 {
		return nil, status
	}
	return announcementItem(ctx, db, actor, row, roster)
}

type AnnouncementQuery struct {
	Group, Status, Cursor string
	Size                  int
	Voting                *bool
}

func AnnouncementsPage(ctx context.Context, db *mongo.Database, actor string, q AnnouncementQuery) (bson.M, int) {
	roster, status := announcementAudience(ctx, db, actor, q.Group, false)
	if status != 200 {
		return nil, status
	}
	if q.Status == "" {
		q.Status = "published"
	}
	if !slices.Contains(announcementStates, q.Status) {
		return nil, 400
	}
	if q.Status != "published" && !slices.Contains(roster.admins, actor) {
		return nil, 403
	}
	page, size, ok := casePage(q.Cursor, q.Size)
	if !ok {
		return nil, 400
	}
	filter := bson.M{"communityId": q.Group, "status": q.Status}
	if q.Voting != nil {
		filter["voting"] = *q.Voting
	}
	opts := options.Find().SetSort(bson.D{{Key: "publishedAtIso", Value: -1}, {Key: "createdAtIso", Value: -1}, {Key: "_id", Value: 1}}).SetLimit(int64(size))
	if page > 0 {
		opts.SetSkip(int64(page * size))
	}
	rows, err := store.Find[bson.M](ctx, db.Collection(announcements), filter, opts)
	if err != nil {
		return nil, 503
	}
	view, err := announcementAccess(ctx, db, actor, roster)
	if err != nil {
		return nil, 503
	}
	total := 0
	if q.Voting == nil || *q.Voting {
		total += view.counts["announcement_"+q.Status+"_votes"]
	}
	if q.Voting == nil || !*q.Voting {
		total += view.counts["announcement_"+q.Status+"_notices"]
	}
	var next any
	if (page+1)*size < total {
		next = strconv.Itoa(page + 1)
	}
	items := make([]bson.M, len(rows))
	for i, r := range rows {
		items[i] = view.item(r)
	}
	return bson.M{"items": items, "total": total, "nextCursor": next}, 200
}

func VotingFilter(value string) (*bool, bool) {
	switch strings.ToLower(strings.TrimSpace(value)) {
	case "":
		return nil, true
	case "true", "1", "yes", "on":
		v := true
		return &v, true
	case "false", "0", "no", "off":
		v := false
		return &v, true
	default:
		return nil, false
	}
}
