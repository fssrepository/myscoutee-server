package service

import (
	"math"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/community/dto"
	payment "github.com/fssrepository/myscoutee-server/go/domain/payments/api"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func casePolicies(items []*shared.PolicyItem) (bson.A, bool) {
	if len(items) > 100 {
		return nil, false
	}
	seen := map[string]bool{}
	valid := func(v *string, max int) bool {
		return v != nil && strings.TrimSpace(*v) != "" && util.Length(*v) <= max
	}
	policies := bson.A{}
	for _, p := range items {
		if p == nil || !valid(p.ID, 100) || seen[*p.ID] || !valid(p.Title, 120) || !valid(p.Description, 4000) || p.Required == nil {
			return nil, false
		}
		seen[*p.ID] = true
		policies = append(policies, bson.M{"id": *p.ID, "title": *p.Title, "description": *p.Description, "required": *p.Required})
	}
	return policies, true
}
func applyOffer(row bson.M, actor string, cmd dto.CaseCommand, c CaseConversation) int {
	manager := c.Owner == actor
	offers, _ := row["offers"].(bson.A)
	index := -1
	for i, v := range offers {
		if o, ok := v.(bson.M); ok && documentID(o) == cmd.OfferID {
			index = i
			break
		}
	}
	if cmd.Action != "offer" && cmd.Action != "edit-offer" {
		if !manager {
			return 403
		}
		if index < 0 || row["status"] == "trash" {
			return 409
		}
		offers[index].(bson.M)["status"] = map[string]string{"accept-offer": "accepted", "reject-offer": "rejected", "pending-offer": "pending"}[cmd.Action]
		return 200
	}
	editing := cmd.Action == "edit-offer"
	var own bson.M
	if membership, _ := c.membership(actor); membership == "accepted" {
		for _, s := range caseDocuments(row, "support") {
			if s["accountId"] == actor && s["status"] == "accepted" {
				own = s
				break
			}
		}
	}
	if editing && !manager || !editing && own == nil {
		return 403
	}
	if editing && index < 0 || row["status"] != "open" && row["status"] != "in-progress" {
		return 409
	}
	if cmd.Amount == nil || math.IsNaN(*cmd.Amount) || math.IsInf(*cmd.Amount, 0) || *cmd.Amount < 0 || *cmd.Amount > 100000000 || cmd.Note == nil || util.Length(*cmd.Note) > 4000 ||
		cmd.WorkPolicy != nil && util.Length(*cmd.WorkPolicy) > 4000 || cmd.RefundPolicy != nil && util.Length(*cmd.RefundPolicy) > 4000 {
		return 400
	}
	if _, ok := payment.CurrencyDigits(cmd.Currency); !ok {
		return 400
	}
	work, ok := casePolicies(cmd.WorkPolicies)
	if !ok {
		return 400
	}
	refund, ok := casePolicies(cmd.RefundPolicies)
	if !ok {
		return 400
	}
	var offer bson.M
	if editing {
		offer = offers[index].(bson.M)
	} else {
		offer = bson.M{"_id": util.UUID(), "providerAccountId": actor, "serviceId": own["serviceId"], "status": "pending", "createdAtIso": util.ISO(time.Now().UTC())}
		row["offers"] = append(offers, offer)
	}
	offer["amount"], offer["currency"], offer["note"] = *cmd.Amount, cmd.Currency, *cmd.Note
	offer["workPolicy"], offer["refundPolicy"] = cmd.WorkPolicy, cmd.RefundPolicy
	offer["workPolicies"], offer["refundPolicies"] = work, refund
	return 200
}
