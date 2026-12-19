package service

import (
	"context"
	"regexp"
	"slices"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

var ticketPattern = regexp.MustCompile("(?i)^TKT-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")

func normalizeTicket(code string) string {
	code = strings.TrimSpace(code)
	if !ticketPattern.MatchString(code) {
		return ""
	}
	return "TKT-" + strings.ToLower(code[4:])
}

type CheckInResult struct {
	Reason string
	Ticket bson.M
	Event  bson.M
	Role   string
}

func (r CheckInResult) TicketID() string { return memberID(r.Ticket) }

func ticketAdmin(event bson.M, uid string) bool {
	return uid != "" && (memberText(event, "creatorUserId") == uid || slices.Contains(accounts.ProfileStrings(event["admins"]), uid))
}
func ticketActive(event bson.M) bool {
	return event["status"] == "A" && memberText(event, "cancelledAtIso") == ""
}
func ticketCanonical(ctx context.Context, db *mongo.Database, id string) (bson.M, error) {
	rows, err := store.Find[bson.M](ctx, db.Collection("events"), bson.M{"sourceId": id, "$expr": bson.M{"$eq": bson.A{"$ownerUserId", "$creatorUserId"}}}, options.Find().SetProjection(bson.M{"sourceId": 1, "updatedDate": 1, "creatorUserId": 1, "admins": 1, "title": 1, "subtitle": 1, "timeframe": 1, "startAtIso": 1, "endAtIso": 1, "status": 1, "ticketing": 1, "expired": 1, "cancelledAtIso": 1, "imageUrl": 1}))
	if err != nil {
		return nil, err
	}
	var canonical bson.M
	for _, row := range rows {
		if canonical == nil || util.SortableDate(memberText(row, "updatedDate")) > util.SortableDate(memberText(canonical, "updatedDate")) {
			canonical = row
		}
	}
	return canonical, nil
}

func projectAttendance(ctx context.Context, db *mongo.Database, ticket bson.M) error {
	used, scanner := memberText(ticket, "usedAtIso"), memberText(ticket, "usedByUserId")
	if util.ParseExactInstant(used) == nil || scanner == "" || memberID(ticket) == "" {
		return nil
	}
	filter := bson.M{"ownerType": "event", "ownerId": ticket["eventId"], "userId": ticket["holderUserId"], "status": "accepted", "checkedInAtIso": bson.M{"$in": bson.A{nil, ""}}}
	update := bson.M{"attendanceStatus": "checked-in", "checkedInAtIso": used, "checkedInByUserId": scanner, "checkedInTicketId": memberID(ticket), "updatedDate": used, "updatedUser": scanner}
	_, err := db.Collection("activityMembers").UpdateOne(ctx, filter, bson.M{"$set": update})
	return err
}

func CheckIn(ctx context.Context, db *mongo.Database, code string, user bson.M, now time.Time) (CheckInResult, error) {
	invalid := func(reason string) (CheckInResult, error) { return CheckInResult{Reason: reason}, nil }
	actor := memberText(user, "userId")
	code = normalizeTicket(code)
	if actor == "" {
		return invalid("not_authorized")
	}
	if code == "" {
		return invalid("invalid_code")
	}
	tickets := db.Collection("eventTickets")
	var ticket bson.M
	err := tickets.FindOne(ctx, bson.M{"code": code}).Decode(&ticket)
	if err == mongo.ErrNoDocuments {
		return invalid("not_found")
	}
	if err != nil {
		return CheckInResult{}, err
	}
	id, holder := memberText(ticket, "eventId"), memberText(ticket, "holderUserId")
	if id == "" || holder == "" {
		return invalid("not_found")
	}
	state := memberText(ticket, "status")
	if state == "D" {
		return invalid("revoked")
	}
	if state != "A" && !strings.EqualFold(state, "active") {
		return invalid("not_found")
	}
	event, err := ticketCanonical(ctx, db, id)
	if err != nil {
		return CheckInResult{}, err
	}
	if event == nil {
		return invalid("event_unavailable")
	}
	allowed, err := access.CanManageEvent(ctx, db, id, user)
	if err != nil {
		return CheckInResult{}, err
	}
	if !allowed {
		return invalid("not_authorized")
	}
	if !ticketActive(event) {
		return invalid("event_unavailable")
	}
	if event["ticketing"] != true || ticketAdmin(event, holder) {
		return invalid("revoked")
	}
	var member bson.M
	err = db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": "event", "ownerId": id, "userId": holder, "status": "accepted"}, options.FindOne().SetProjection(bson.M{"role": 1})).Decode(&member)
	if err == mongo.ErrNoDocuments {
		return invalid("revoked")
	}
	if err != nil {
		return CheckInResult{}, err
	}
	result := CheckInResult{Ticket: ticket, Event: event, Role: memberText(member, "role"), Reason: "already_used"}
	if memberText(ticket, "usedAtIso") != "" {
		return result, projectAttendance(ctx, db, ticket)
	}
	end := util.ParseInstant(memberText(event, "endAtIso"))
	if event["expired"] == true || end != nil && !end.After(now) {
		return invalid("expired")
	}
	if end == nil {
		return invalid("event_unavailable")
	}
	// Only the first scan can acquire an unused credential, even across API replicas.
	key := store.MongoID(memberID(ticket))
	filter := bson.M{"_id": key, "code": code, "status": "A", "usedAtIso": bson.M{"$in": bson.A{nil, ""}}}
	update := bson.M{"$set": bson.M{"usedAtIso": util.ISO(now), "usedByUserId": actor}}
	var current bson.M
	err = tickets.FindOneAndUpdate(ctx, filter, update, options.FindOneAndUpdate().SetReturnDocument(options.After)).Decode(&current)
	if err == mongo.ErrNoDocuments {
		err = tickets.FindOne(ctx, bson.M{"_id": key}).Decode(&current)
		if err == mongo.ErrNoDocuments || err == nil && memberText(current, "usedAtIso") == "" {
			return invalid("revoked")
		}
	} else if err == nil {
		result.Reason = "valid"
	}
	if err != nil {
		return CheckInResult{}, err
	}
	result.Ticket = current
	return result, projectAttendance(ctx, db, current)
}

func EnsureTicketIndexes(ctx context.Context, db *mongo.Database) error {
	_, err := db.Collection("eventTickets").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "code", Value: 1}}, Options: options.Index().SetName("event_ticket_code").SetUnique(true)},
		{Keys: bson.D{{Key: "eventId", Value: 1}, {Key: "holderUserId", Value: 1}}, Options: options.Index().SetName("event_ticket_active_event_holder").SetUnique(true).SetPartialFilterExpression(bson.M{"status": "A"})},
		{Keys: bson.D{{Key: "eventId", Value: 1}, {Key: "usedAtIso", Value: 1}}, Options: options.Index().SetName("event_ticket_event_used")},
	})
	return err
}

// Keep historical codes, including their first scan. Re-admission gets a new credential.
func synchronizeTickets(ctx context.Context, db *mongo.Database, event bson.M, eligible map[string]bool, now string) error {
	id := memberText(event, "sourceId")
	tickets := db.Collection("eventTickets")
	existing, err := store.Find[bson.M](ctx, tickets, bson.M{"eventId": id}, options.Find().SetProjection(bson.M{"status": 1, "holderUserId": 1}))
	if err != nil {
		return err
	}
	enabled := event["ticketing"] == true && ticketActive(event)
	active := map[string]bool{}
	revoke := bson.A{}
	for _, row := range existing {
		state := memberText(row, "status")
		if state != "A" && !strings.EqualFold(state, "active") {
			continue
		}
		uid := memberText(row, "holderUserId")
		if !enabled || !eligible[uid] || ticketAdmin(event, uid) {
			revoke = append(revoke, store.MongoID(memberID(row)))
		} else if state == "A" {
			active[uid] = true
		}
	}
	if len(revoke) > 0 {
		_, err = tickets.UpdateMany(ctx, bson.M{"_id": bson.M{"$in": revoke}}, bson.M{"$set": bson.M{"status": "D"}})
		if err != nil {
			return err
		}
	}
	if !enabled {
		return nil
	}
	for uid := range eligible {
		if active[uid] || ticketAdmin(event, uid) {
			continue
		}
		// A membership may change while the ticket list is being reconciled.
		current, err := ticketCanonical(ctx, db, id)
		if err != nil {
			return err
		}
		if !ticketActive(current) || current["ticketing"] != true || ticketAdmin(current, uid) {
			continue
		}
		err = db.Collection("activityMembers").FindOne(ctx, bson.M{"ownerType": "event", "ownerId": id, "userId": uid, "status": "accepted"}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
		if err == mongo.ErrNoDocuments {
			continue
		}
		if err != nil {
			return err
		}
		for range 5 {
			_, err = tickets.InsertOne(ctx, bson.M{"code": "TKT-" + util.UUID(), "eventId": id, "holderUserId": uid, "status": "A", "issuedAtIso": now})
			if err == nil {
				break
			}
			if !mongo.IsDuplicateKeyError(err) {
				return err
			}
			err = tickets.FindOne(ctx, bson.M{"eventId": id, "holderUserId": uid, "status": "A"}).Err()
			if err == nil {
				break
			}
			if err != mongo.ErrNoDocuments {
				return err
			}
		}
	}
	return nil
}
