package controller

import (
	"encoding/json"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"github.com/fssrepository/myscoutee-server/go/domain/operator/service"
	"github.com/fssrepository/myscoutee-server/go/domain/registry"
	"go.mongodb.org/mongo-driver/v2/bson"
	"io"
	"net/http"
	"strconv"
	"strings"
)

func handleNetwork(s service.OperatorRegistry, r *http.Request) (bson.M, int) {
	if r.Method == http.MethodPost {
		return handleAction(s, r)
	}
	q := r.URL.Query()
	var limit *int32
	if raw := q.Get("limit"); raw != "" {
		n, err := strconv.ParseInt(raw, 10, 32)
		if err != nil {
			return nil, 400
		}
		limit = new(int32(n))
	}
	if r.URL.Path == "/operator/announcements" {
		var expired bool
		switch strings.ToLower(strings.TrimSpace(q.Get("includeExpired"))) {
		case "1", "true", "on", "yes":
			expired = true
		case "", "0", "false", "off", "no":
		default:
			return nil, 400
		}
		return s.Announcements(r.Context(), registry.AnnouncementQuery{Kind: strings.TrimSpace(q.Get("kind")), Severity: strings.TrimSpace(q.Get("severity")), Channel: strings.TrimSpace(q.Get("channel")), Cursor: strings.TrimSpace(q.Get("cursor")), Limit: limit, IncludeExpired: expired})
	}
	group := r.PathValue("groupId")
	if group != "" && strings.TrimSpace(group) == "" {
		return nil, 400
	}
	return s.Leaderboard(r.Context(), registry.LeaderboardQuery{View: q.Get("view"), ThroughPeriod: q.Get("throughPeriod"), Limit: limit, Cursor: q.Get("cursor"), Group: group})
}

func handleAction(s service.OperatorRegistry, r *http.Request) (bson.M, int) {
	type actionBody struct {
		Action, OperatorName, OperatorAvatarURL, ClientToken, TokenID, LinkID, ReferenceID, IdempotencyKey string
		TokenTTLSeconds                                                                                    int64
	}
	var body *actionBody
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil && err != io.EOF {
		return nil, 400
	}
	if body == nil {
		switch r.URL.Path {
		case "/operator/network/actions", "/operator/claim/client-token/revoke", "/operator/claim/group-link/revoke":
			return nil, 400
		}
		body = &actionBody{}
	}
	q := p.OperatorActionRequest{IdempotencyKey: body.IdempotencyKey}
	switch r.URL.Path {
	case "/operator/network/actions":
		q.Action = strings.TrimSpace(body.Action)
		if q.Action == "" || q.Action == p.OperatorActionClaim {
			return nil, 400
		}
		q.OperatorName, q.OperatorAvatarURL, q.ClientToken, q.TokenTTLSeconds, q.TokenID, q.LinkID = body.OperatorName, body.OperatorAvatarURL, body.ClientToken, body.TokenTTLSeconds, body.TokenID, body.LinkID
	case "/operator/claim/withdraw":
		q.Action = p.OperatorActionWithdrawClaim
	case "/operator/claim/client-token":
		q.Action = p.OperatorActionIssueClientToken
		q.TokenTTLSeconds = body.TokenTTLSeconds
	case "/operator/claim/client-token/revoke":
		q.Action = p.OperatorActionRevokeClientToken
		q.TokenID = body.ReferenceID
	case "/operator/claim/group-link/revoke":
		q.Action = p.OperatorActionRevokeGroupLink
		q.LinkID = body.ReferenceID
	case "/operator/deployment/deactivate":
		q.Action = p.OperatorActionDeactivateDeployment
	case "/operator/deployment/reactivate":
		q.Action = p.OperatorActionReactivateDeployment
	default:
		return nil, 404
	}
	return s.ApplyAction(r.Context(), q)
}

func claim(s service.OperatorRegistry, r *http.Request, user bson.M) (bson.M, int) {
	if r.Method == http.MethodGet {
		return s.ClaimOverview(r.Context())
	}
	if r.URL.Path == "/operator/claim/redeem" {
		var req *struct{ ClientToken, IdempotencyKey string }
		if json.NewDecoder(r.Body).Decode(&req) != nil || req == nil {
			return nil, 400
		}
		return s.ClaimMutation(r.Context(), nil, req.ClientToken, req.IdempotencyKey, "")
	}
	var req *service.ClaimRequest
	if json.NewDecoder(r.Body).Decode(&req) != nil || req == nil {
		return nil, 400
	}
	var image string
	images, _ := user["images"].(bson.A)
	for _, value := range images {
		if url, ok := value.(string); ok && strings.HasPrefix(strings.TrimSpace(url), "https://") {
			image = strings.TrimSpace(url)
			break
		}
	}
	return s.ClaimMutation(r.Context(), req, "", r.Header.Get("Idempotency-Key"), image)
}
