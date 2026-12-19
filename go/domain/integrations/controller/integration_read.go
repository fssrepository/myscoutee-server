package controller

import (
	"cmp"
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/domain/integrations/config"
	base "github.com/fssrepository/myscoutee-base/server/go/domain/integrations/controller"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	ratedto "github.com/fssrepository/myscoutee-server/go/domain/affinity/dto"
	rates "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	assetdto "github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	campaigns "github.com/fssrepository/myscoutee-server/go/domain/campaigns/service"
	community "github.com/fssrepository/myscoutee-server/go/domain/community/service"
	eventapi "github.com/fssrepository/myscoutee-server/go/domain/events/controller"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/dto"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
	capabilities "github.com/fssrepository/myscoutee-server/go/domain/integrations/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"net/http"
	"strconv"
	"strings"
)

func registerReads(bind base.Bind) {
	bind("GET /integrations/v1/events", readEvents)
	bind("GET /integrations/v1/events/{id}/details", readEvents)
	bind("GET /integrations/v1/ratings", readRatings)
	bind("GET /integrations/v1/campaigns", readCampaign(false))
	bind("GET /integrations/v1/campaigns/{id}", readCampaign(false))
	bind("GET /integrations/v1/campaign-history/{id}", readCampaign(true))
	for _, resource := range []string{"cases", "services", "announcements"} {
		bind("GET /integrations/v1/"+resource, readCommunity(resource))
		bind("GET /integrations/v1/"+resource+"/{id}", readCommunity(resource))
	}
	bind("GET /integrations/v1/scheduled-tasks", readCommunity("scheduled-tasks"))
	bind("GET /integrations/v1/assets", readAssets)
	bind("GET /integrations/v1/assets/{id}", readAssets)
	bind("GET /integrations/v1/groups", readGroups)
	bind("GET /integrations/v1/groups/{id}", readGroups)
}

func readAssets(c *config.Client, r *http.Request) (bson.M, int) {
	if !c.PersonalRead() {
		return nil, 403
	}
	var result any
	if id := r.PathValue("id"); id != "" {
		detail, err := assets.AssetDetail(r.Context(), c.Accounts.DB, c.Profile, strings.TrimSpace(id), "", "")
		if err != nil {
			return nil, 503
		}
		if detail == nil {
			return nil, 404
		}
		result = detail
	} else {
		size, ok := pageLimit(r)
		if !ok {
			return nil, 400
		}
		params := r.URL.Query()
		q := assetdto.AssetExploreQuery{Type: cmp.Or(params.Get("type"), "Transport"), Category: params.Get("category"), PageSize: &size, Cursor: params.Get("cursor")}
		page, err := assets.QueryVisibleAssetsPage(r.Context(), c.Accounts.DB, c.Profile, q)
		if err != nil {
			return nil, 503
		}
		result = page
	}
	return readDetail(result)
}

func readEvents(c *config.Client, r *http.Request) (bson.M, int) {
	if !c.PersonalRead() {
		return nil, 403
	}
	if id := r.PathValue("id"); id != "" {
		detail, err := events.LoadEventDetail(r.Context(), c.Accounts.DB, c.Profile, id)
		if err != nil {
			return nil, 503
		}
		if detail == nil {
			return nil, 404
		}
		return readDetail(detail)
	}
	size, ok := pageLimit(r)
	if !ok {
		return nil, 400
	}
	q := r.URL.Query()
	bucket := q.Get("bucket")
	switch bucket {
	case "", "events":
		bucket = "items"
	case "hosting":
		bucket = "my-events"
	case "attending", "invitations", "trash":
	default:
		return nil, 400
	}
	limit := int32(size)
	result, err := eventapi.ListReads().List(r.Context(), c.Accounts.DB, c.Profile, bucket, &limit, q.Get("cursor"))
	page, ok := result.(bson.M)
	if err != nil || !ok {
		return nil, 503
	}
	return page, 200
}

func readRatings(c *config.Client, r *http.Request) (bson.M, int) {
	if !c.PersonalRead() {
		return nil, 403
	}
	size, ok := pageLimit(r)
	if !ok {
		return nil, 400
	}
	params := r.URL.Query()
	limit, sort := int32(size), "recent"
	q := ratedto.RateQuery{UserID: c.OwnerUserID, Mode: cmp.Or(params.Get("mode"), "single"), Direction: cmp.Or(params.Get("direction"), "given"), Sort: &sort, Limit: &limit}
	if value := params.Get("cursor"); value != "" {
		q.Cursor = &value
	}
	if value := params.Get("campaignId"); value != "" {
		q.CampaignID = &value
	}
	page, err := rates.QueryRatePage(r.Context(), c.Accounts.DB, c.Profile, q, profiles.GameCard)
	if err != nil {
		return nil, 503
	}
	return bson.M{"items": page.Items, "total": page.Total, "nextCursor": page.NextCursor, "users": page.Users, "gameCounter": page.GameCounter}, 200
}

func readDetail(result any) (bson.M, int) {
	var row bson.M
	data, err := json.Marshal(result)
	if err != nil || json.Unmarshal(data, &row) != nil {
		return nil, 503
	}
	return row, 200
}

func readGroups(c *config.Client, r *http.Request) (bson.M, int) {
	if !c.PersonalRead() {
		return nil, 403
	}
	var q dto.Query
	if r.PathValue("id") == "" {
		params := r.URL.Query()
		n, ok := pageLimit(r)
		if !ok {
			return nil, 400
		}
		q = dto.Query{Bucket: cmp.Or(params.Get("bucket"), "explore"), Category: params.Get("category"), Limit: int32(n), Cursor: params.Get("cursor")}
	}
	return groups.Read(r.Context(), c.Accounts.DB, c.Profile, q, r.PathValue("id"), false)
}

func pageLimit(r *http.Request) (int, bool) {
	n, err := strconv.ParseInt(cmp.Or(r.URL.Query().Get("limit"), "20"), 10, 32)
	return int(n), err == nil && base.PageLimit(int(n)) == nil
}
func integrationCommunity(c *config.Client, r *http.Request) (string, int) {
	if c.Admin || c.Operator {
		return "", 403
	}
	group, _ := c.Profile["workspaceGroupId"].(string)
	kind, status := capabilities.GroupKind(r.Context(), c.Accounts.DB, group)
	if status != 200 {
		return "", status
	}
	if kind != "community" {
		return "", 403
	}
	return community.Actor(r.Context(), c.Accounts.DB, c.Profile)
}

func readCampaign(history bool) base.ClientHandler {
	return func(c *config.Client, r *http.Request) (bson.M, int) {
		if !c.PersonalRead() {
			return nil, 403
		}
		db, ctx := c.Accounts.DB, r.Context()
		viewer, status := campaigns.Actor(ctx, db, c.Profile)
		if status != 200 {
			return nil, status
		}
		id := r.PathValue("id")
		if id != "" && !history {
			return campaigns.Detail(ctx, db, viewer, id)
		}
		limit, ok := pageLimit(r)
		if !ok {
			return nil, 400
		}
		q := r.URL.Query()
		if history {
			return campaigns.History(ctx, db, viewer, id, q.Get("cursor"), limit)
		}
		return campaigns.Page(ctx, db, viewer, campaigns.Query{Scope: q.Get("scope"), Status: q.Get("status"), Kind: q.Get("kind"), Category: q.Get("category"), Size: limit, Cursor: q.Get("cursor")})
	}
}

func readCommunity(resource string) base.ClientHandler {
	return func(c *config.Client, r *http.Request) (bson.M, int) {
		if !c.PersonalRead() {
			return nil, 403
		}
		actor, status := integrationCommunity(c, r)
		if status != 0 {
			return nil, status
		}
		db, ctx := c.Accounts.DB, r.Context()
		if id := r.PathValue("id"); id != "" {
			switch resource {
			case "cases":
				return community.CaseDetail(ctx, db, actor, id, false)
			case "services":
				return community.OfferingDetail(ctx, db, actor, id)
			case "announcements":
				return community.AnnouncementDetail(ctx, db, actor, id)
			}
		}
		limit, ok := pageLimit(r)
		if !ok {
			return nil, 400
		}
		q := r.URL.Query()
		cursor, state := q.Get("cursor"), q.Get("status")
		switch resource {
		case "cases":
			return community.CasesPage(ctx, db, actor, community.CaseQuery{Status: state, CaseType: q.Get("caseType"), PageSize: limit, Cursor: cursor})
		case "services":
			return community.OfferingsPage(ctx, db, actor, community.OfferingQuery{Scope: cmp.Or(q.Get("scope"), "own"), Status: cmp.Or(state, "published"), Category: q.Get("category"), Size: limit, Cursor: cursor})
		case "announcements":
			if !q.Has("communityId") {
				return nil, 400
			}
			voting, ok := community.VotingFilter(q.Get("voting"))
			if !ok {
				return nil, 400
			}
			return community.AnnouncementsPage(ctx, db, actor, community.AnnouncementQuery{Group: q.Get("communityId"), Status: state, Size: limit, Cursor: cursor, Voting: voting})
		case "scheduled-tasks":
			return community.TasksPage(ctx, db, actor, cmp.Or(state, "active"), cursor, limit)
		}
		return nil, 404
	}
}
