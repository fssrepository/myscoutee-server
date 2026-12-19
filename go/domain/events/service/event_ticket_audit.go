package service

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"time"
)

func (r CheckInResult) RecordReplay(ctx context.Context, db *mongo.Database, actor string, at time.Time) error {
	now := util.ISO(at)
	_, err := db.Collection("eventTicketAudit").InsertOne(ctx, bson.M{
		"action": "check-in-replay", "result": "already_used", "ticketId": r.TicketID(), "eventId": r.Event["sourceId"], "holderUserId": r.Ticket["holderUserId"],
		"actorUserId": actor, "attemptedAtIso": now, "originalUsedAtIso": memberText(r.Ticket, "usedAtIso"), "originalUsedByUserId": memberText(r.Ticket, "usedByUserId"), "createdDate": now,
	})
	return err
}
