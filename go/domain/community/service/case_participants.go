package service

import (
	"context"
	"slices"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

type CaseSupport struct {
	Service *string `bson:"serviceId" json:"serviceId"`
	Account string  `bson:"accountId" json:"accountId"`
	Status  string  `bson:"status" json:"status"`
}

type CaseConversation struct {
	ID           string            `bson:"_id" json:"id"`
	Updated      string            `bson:"updatedAtIso" json:"updatedAtIso"`
	Title        string            `bson:"title" json:"title"`
	Base         string            `bson:"baseGroupId" json:"baseGroupId"`
	Owner        string            `bson:"ownerAccountId" json:"ownerAccountId"`
	Audience     []string          `bson:"audienceAccountIds" json:"audienceAccountIds"`
	Participants []string          `bson:"participantAccountIds" json:"participantAccountIds"`
	Chat         []string          `bson:"chatAccountIds" json:"chatAccountIds"`
	States       map[string]string `bson:"memberStates" json:"memberStates"`
	Support      []CaseSupport     `bson:"support" json:"support"`
	Offers       []struct {
		ID       string  `bson:"id" json:"id"`
		MongoID  string  `bson:"_id"`
		Provider string  `bson:"providerAccountId" json:"providerAccountId"`
		Amount   float64 `bson:"amount" json:"amount"`
		Currency string  `bson:"currency" json:"currency"`
	} `bson:"offers" json:"offers"`
}

func (c CaseConversation) membership(account string) (string, bool) {
	if account == "" || c.Base != groups.BaseIDs[1] || !slices.Contains(c.Participants, account) {
		return "", false
	}
	// Cases created before invitations existed treat participants as accepted.
	status, support := "accepted", false
	for _, s := range c.Support {
		if s.Account == account {
			status, support = s.Status, true
			break
		}
	}
	if explicit, ok := c.States[account]; ok {
		status = explicit
	}
	return status, support
}
func (c CaseConversation) Participation(account string) (bool, bool) {
	status, support := c.membership(account)
	if status != "accepted" {
		return false, false
	}
	regular := !support || c.Owner == account || slices.Contains(c.Audience, account)
	return true, regular
}

func (c CaseConversation) Includes(account, offer string) bool {
	active, regular := c.Participation(account)
	if !active {
		return false
	}
	if offer == "" {
		return regular || slices.Contains(c.Chat, account)
	}
	for _, item := range c.Offers {
		if item.ID == offer || item.MongoID == offer {
			return regular || item.Provider == account
		}
	}
	return false
}

func Participant(ctx context.Context, db *mongo.Database, id, account, offer string) (bool, error) {
	row, err := Conversation(ctx, db, id)
	return row != nil && row.Includes(account, offer), err
}

func Conversation(ctx context.Context, db *mongo.Database, id string) (*CaseConversation, error) {
	return store.One[CaseConversation](db.Collection("serviceCases").FindOne(ctx, bson.M{"_id": store.MongoID(id)}))
}
