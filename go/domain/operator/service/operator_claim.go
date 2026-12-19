package service

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"github.com/fssrepository/myscoutee-server/go/domain/registry"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"strconv"
)

const claimID = "deployment-operator-claim"
const claimCollection = "operatorClaimSubmissionSnapshots"

type ClaimRequest struct {
	LegalName                string `json:"legalName" bson:"legalName"`
	RegistrationNumber       string `json:"registrationNumber" bson:"registrationNumber"`
	Jurisdiction             string `json:"jurisdiction" bson:"jurisdiction"`
	RegisteredAddress        string `json:"registeredAddress" bson:"registeredAddress"`
	Website                  string `json:"website" bson:"website"`
	VerificationContactName  string `json:"verificationContactName" bson:"verificationContactName"`
	VerificationContactRole  string `json:"verificationContactRole" bson:"verificationContactRole"`
	VerificationContactEmail string `json:"verificationContactEmail" bson:"verificationContactEmail"`
	AuthorityAttested        bool   `json:"authorityAttested" bson:"authorityAttested"`
}
type submission struct {
	ClaimRequest `bson:",inline"`
	ID           string `bson:"_id"`
	Schema       int    `bson:"schemaVersion"`
	Scope        string `bson:"registryScope"`
	Deployment   string `bson:"deploymentId"`
	Group        string `bson:"operatorGroupId"`
	SubmittedAt  string `bson:"submittedAt"`
	SubmittedBy  string `bson:"submittedBy"`
}

func (s OperatorRegistry) loadSubmission(ctx context.Context, n *registry.Network, v *registry.ClaimStatus) (*ClaimRequest, int) {
	if !v.Claimed || v.Group == "" || v.SubmittedAt == "" || v.Capability != "AVAILABLE" {
		return nil, 200
	}
	var stored submission
	err := s.DB.Collection(claimCollection).FindOne(ctx, bson.M{"_id": claimID}).Decode(&stored)
	if err == mongo.ErrNoDocuments {
		return nil, 200
	}
	if err != nil {
		return nil, 503
	}
	if stored.Schema != 1 {
		return nil, 500
	}
	if stored.Scope != n.Scope() || stored.Deployment != n.DeploymentID() || stored.Group != v.Group || stored.SubmittedAt != v.SubmittedAt {
		return nil, 200
	}
	return &stored.ClaimRequest, 200
}
func (s OperatorRegistry) claimStatus(v *registry.ClaimStatus, row *p.LeaderboardRowDto) bson.M {
	num, den := "0", "1"
	var actor any
	if v.Claimed {
		actor = s.Actor
		if row != nil {
			num, den = row.ShareNumerator, row.ShareDenominator
		}
	}
	a, _ := strconv.ParseFloat(num, 64)
	b, _ := strconv.ParseFloat(den, 64)
	return bson.M{"claimed": v.Claimed, "claimedAt": mapper.Nullable(v.ClaimedAt), "claimantUserId": actor, "claimantName": mapper.Nullable(v.Name), "claimantAvatarUrl": mapper.Nullable(v.Avatar), "operatorGroupId": mapper.Nullable(v.Group), "activeLinkId": mapper.Nullable(v.Link), "sharePercent": a / b * 100, "shareNumerator": num, "shareDenominator": den, "verificationCapability": v.Capability, "verificationUnavailableReason": mapper.Nullable(v.Reason), "verificationStatus": v.Status, "verificationSubmittedAt": mapper.Nullable(v.SubmittedAt), "legalName": mapper.Nullable(v.LegalName), "eligibilityStatus": mapper.Nullable(v.Eligibility)}
}

func (s OperatorRegistry) ClaimOverview(ctx context.Context) (bson.M, int) {
	n, code := s.network(ctx)
	if code != 200 {
		return nil, code
	}
	defer n.Close()
	v, err := n.ClaimStatus(ctx)
	if err != nil {
		return nil, networkStatus(err)
	}
	req, code := s.loadSubmission(ctx, n, v)
	if code != 200 {
		return nil, code
	}
	var row *p.LeaderboardRowDto
	if v.Claimed && v.Group != "" {
		row, _, _ = n.ClaimedRows(ctx, v.Group, "")
	}
	return bson.M{"status": s.claimStatus(v, row), "submission": req}, 200
}

func (s OperatorRegistry) ClaimMutation(ctx context.Context, req *ClaimRequest, token, key, avatar string) (bson.M, int) {
	n, code := s.network(ctx)
	if code != 200 {
		return nil, code
	}
	defer n.Close()
	previous := ""
	var action p.OperatorActionRequest
	redeem := req == nil
	if redeem {
		prev, err := n.ClaimStatus(ctx)
		if err != nil {
			return nil, networkStatus(err)
		}
		if prev.Capability != "AVAILABLE" {
			return nil, 502
		}
		if prev.Claimed {
			previous = prev.Group
		}
		action = p.OperatorActionRequest{Action: p.OperatorActionRedeemClientToken, ClientToken: token, IdempotencyKey: key}
	} else {
		action = p.OperatorActionRequest{Action: p.OperatorActionClaim, IdempotencyKey: key, OperatorAvatarURL: avatar, LegalName: req.LegalName, RegistrationNumber: req.RegistrationNumber, Jurisdiction: req.Jurisdiction, RegisteredAddress: req.RegisteredAddress, Website: req.Website, VerificationContactName: req.VerificationContactName, VerificationContactRole: req.VerificationContactRole, VerificationContactEmail: req.VerificationContactEmail, AuthorityAttested: req.AuthorityAttested}
	}
	if _, err := n.Apply(ctx, action); err != nil {
		return nil, networkStatus(err)
	}
	v, err := n.ClaimStatus(ctx)
	if err != nil {
		return nil, networkStatus(err)
	}
	if v.Capability != "AVAILABLE" || v.Group == "" {
		return nil, 502
	}
	current, old, err := n.ClaimedRows(ctx, v.Group, previous)
	if err != nil {
		return nil, networkStatus(err)
	}
	if current == nil {
		return nil, 502
	}
	entry := leaderboardRow(*current)
	upserts := []bson.M{entry}
	removed, delta := []string{n.DeploymentID()}, 0
	if !redeem {
		doc := submission{*req, claimID, 1, n.Scope(), n.DeploymentID(), v.Group, v.SubmittedAt, s.Actor}
		if _, err = s.DB.Collection(claimCollection).ReplaceOne(ctx, bson.M{"_id": claimID}, doc, options.Replace().SetUpsert(true)); err != nil {
			return nil, 503
		}
	} else {
		req, code = s.loadSubmission(ctx, n, v)
		if code != 200 {
			return nil, code
		}
		switch {
		case previous == v.Group:
			removed = []string{}
		case old != nil:
			upserts = append(upserts, leaderboardRow(*old))
			removed = []string{}
		case previous != "":
			removed = []string{previous}
			delta = -1
		default:
			delta = -1
		}
	}
	return bson.M{"status": s.claimStatus(v, current), "submission": req, "leaderboardEntry": entry, "leaderboardUpserts": upserts, "removedLeaderboardEntryIds": removed, "leaderboardTotalDelta": delta}, 200
}
