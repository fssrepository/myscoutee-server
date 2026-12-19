package repository

import (
	"context"
	"crypto/sha256"
	"errors"
	"fmt"
	"strconv"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/api"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const ContactOperations = "contactAccessOperations"

type ContactOperation struct {
	ID        string               `bson:"_id"`
	PairID    string               `bson:"pairId"`
	Actor     string               `bson:"actor"`
	Target    string               `bson:"target"`
	Workspace *string              `bson:"workspace"`
	Change    api.Change           `bson:"change"`
	Contact   dto.NavigatorContact `bson:"contact"`
	Receipt   *api.Change          `bson:"receipt"`
	Lease     string               `bson:"lease"`
	State     string               `bson:"state"`
	Attempts  int                  `bson:"attempts"`
}

func EnsureContactIndexes(ctx context.Context, db *mongo.Database) error {
	_, err := db.Collection("navigatorContacts").Indexes().CreateOne(ctx, mongo.IndexModel{Keys: bson.D{{Key: "userId", Value: 1}}, Options: options.Index().SetName("navigator_contacts_user_id").SetUnique(true)})
	if err != nil {
		return err
	}
	_, err = db.Collection(ContactOperations).Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "state", Value: 1}, {Key: "nextAttemptAt", Value: 1}}},
		{Keys: bson.D{{Key: "pairId", Value: 1}, {Key: "state", Value: 1}}},
		{Keys: bson.D{{Key: "actor", Value: 1}}}, {Keys: bson.D{{Key: "target", Value: 1}}},
	})
	return err
}
func contactHash(value string) string { return fmt.Sprintf("%x", sha256.Sum256([]byte(value))) }

// Spring's Mongo converter maps the nested record's id to _id.
func contactRecord(value any) (bson.M, error) {
	data, err := bson.Marshal(value)
	if err != nil {
		return nil, err
	}
	var obj bson.M
	if err = bson.Unmarshal(data, &obj); err != nil {
		return nil, err
	}
	obj["_id"] = obj["id"]
	delete(obj, "id")
	return obj, nil
}
func AcceptContact(ctx context.Context, db *mongo.Database, actor, target string, workspace any, draft api.Change, contact dto.NavigatorContact) (*ContactOperation, error) {
	v := "null"
	if draft.Version != nil {
		v = strconv.FormatInt(*draft.Version, 10)
	}
	id := contactHash(draft.ID + "@" + v)
	change, err := contactRecord(draft)
	if err != nil {
		return nil, err
	}
	info, err := contactRecord(contact)
	if err != nil {
		return nil, err
	}
	now := time.Now()
	data := bson.M{"pairId": draft.ID, "actor": actor, "target": target, "workspace": workspace, "change": change, "contact": info, "state": "pending", "attempts": 0, "nextAttemptAt": now, "acceptedAt": now}
	var op ContactOperation
	err = db.Collection(ContactOperations).FindOneAndUpdate(ctx, bson.M{"_id": id}, bson.M{"$setOnInsert": data}, options.FindOneAndUpdate().SetUpsert(true).SetReturnDocument(options.After)).Decode(&op)
	if err != nil {
		return nil, err
	}
	if op.Actor != actor || op.Target != target || op.Change.Status != draft.Status || op.Change.RequestedBy != draft.RequestedBy || !sameValue(op.Change.Version, draft.Version) || op.Group() != workspace {
		return nil, ErrContactConflict
	}
	return &op, nil
}
func (op ContactOperation) Group() any {
	if op.Workspace != nil {
		return *op.Workspace
	}
	return nil
}
func sameValue[T comparable](a, b *T) bool {
	return a == nil && b == nil || a != nil && b != nil && *a == *b
}

var ErrContactConflict = errors.New("competing contact decision")

func contactLease(now time.Time) bson.A {
	return bson.A{bson.M{"leaseUntil": nil}, bson.M{"leaseUntil": bson.M{"$lte": now}}}
}
func PendingContacts(ctx context.Context, db *mongo.Database, pair string) ([]ContactOperation, error) {
	q := bson.M{"state": "pending"}
	key := "acceptedAt"
	if pair != "" {
		q["pairId"] = pair
	} else {
		now := time.Now()
		key = "nextAttemptAt"
		q[key] = bson.M{"$lte": now}
		q["$or"] = contactLease(now)
	}
	return store.Find[ContactOperation](ctx, db.Collection(ContactOperations), q, options.Find().SetSort(bson.D{{Key: key, Value: 1}}).SetLimit(20))
}
func ClaimContact(ctx context.Context, db *mongo.Database, id string) (*ContactOperation, error) {
	now := time.Now()
	c := db.Collection(ContactOperations)
	op, err := store.One[ContactOperation](c.FindOneAndUpdate(ctx, bson.M{"_id": id, "state": "pending", "$or": contactLease(now)}, bson.M{"$set": bson.M{"lease": util.UUID(), "leaseUntil": now.Add(time.Minute)}}, options.FindOneAndUpdate().SetReturnDocument(options.After)))
	if err == nil && op == nil {
		return store.One[ContactOperation](c.FindOne(ctx, bson.M{"_id": id, "state": "complete"}))
	}
	return op, err
}

func (op ContactOperation) update(ctx context.Context, db *mongo.Database, changes bson.M) error {
	result, err := db.Collection(ContactOperations).UpdateOne(ctx, bson.M{"_id": op.ID, "state": "pending", "lease": op.Lease}, changes)
	if err == nil && result.MatchedCount != 1 {
		return errors.New("contact operation lease changed")
	}
	return err
}
func (op ContactOperation) Remember(ctx context.Context, db *mongo.Database, receipt api.Change) error {
	record, err := contactRecord(receipt)
	if err != nil {
		return err
	}
	return op.update(ctx, db, bson.M{"$set": bson.M{"receipt": record}})
}
func (op ContactOperation) Finish(ctx context.Context, db *mongo.Database, status int) error {
	unset := bson.M{"lease": "", "leaseUntil": ""}
	if status == 200 {
		unset["lastFailure"] = ""
		return op.update(ctx, db, bson.M{"$set": bson.M{"state": "complete", "completedAt": time.Now()}, "$unset": unset})
	}
	state, reason := "pending", "RETRYABLE"
	if status == 409 {
		state, reason = "conflict", "OWNER_CONFLICT"
	}
	delay := min(300, 5<<min(6, max(0, op.Attempts)))
	return op.update(ctx, db, bson.M{"$set": bson.M{"state": state, "lastFailure": reason, "nextAttemptAt": time.Now().Add(time.Duration(delay) * time.Second)}, "$inc": bson.M{"attempts": 1}, "$unset": unset})
}

func newerContactVersion(field string, version int64) bson.M {
	return bson.M{"$lt": bson.A{bson.M{"$ifNull": bson.A{"$" + field, int64(-1)}}, version}}
}
func (op ContactOperation) ApplyAccounts(ctx context.Context, db *mongo.Database, v api.Change) error {
	if v.Version == nil {
		return errors.New("missing contact version")
	}
	version := *v.Version
	key := contactHash(op.PairID)
	owner, delta := op.Actor, -1
	if v.Status == "pending" {
		owner, delta = op.Target, 1
	}
	field := "contactPermissionCounterVersions." + key
	users := db.Collection("users")
	count := bson.M{"$max": bson.A{0, bson.M{"$add": bson.A{bson.M{"$ifNull": bson.A{"$contactRequestsPending", 0}}, delta}}}}
	res, err := users.UpdateOne(ctx, bson.M{"userId": owner, "$expr": newerContactVersion(field, version)}, bson.A{bson.M{"$set": bson.M{"contactRequestsPending": count, field: version}}})
	if err != nil {
		return err
	}
	if res.MatchedCount == 0 {
		if err := users.FindOne(ctx, bson.M{"userId": owner}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err(); err != nil {
			return err
		}
	}
	if v.Status != "approved" {
		return nil
	}
	profile := db.Collection("navigatorContacts")
	q := bson.M{"userId": op.Actor}
	if _, err := profile.UpdateOne(ctx, q, bson.M{"$setOnInsert": bson.M{"contacts": bson.A{}}}, options.UpdateOne().SetUpsert(true)); err != nil {
		return err
	}
	field = "contactPermissionVersions." + key
	contact := op.Contact
	contact.ID = contact.UserID
	contact.Methods = []dto.NavigatorContactMethod{}
	existing := bson.M{"$ifNull": bson.A{"$contacts", bson.A{}}}
	saved := bson.M{"$in": bson.A{bson.M{"$literal": op.Target}, bson.M{"$ifNull": bson.A{"$contacts.userId", bson.A{}}}}}
	appendContact := bson.M{"$concatArrays": bson.A{existing, bson.M{"$literal": bson.A{contact}}}}
	set := bson.M{"contacts": bson.M{"$cond": bson.A{saved, existing, appendContact}}, field: version, "updatedAtIso": bson.M{"$literal": v.DecidedAtISO}}
	if _, err := profile.UpdateOne(ctx, bson.M{"userId": op.Actor, "$expr": newerContactVersion(field, version)}, bson.A{bson.M{"$set": set}}); err != nil {
		return err
	}
	var row contactProfile
	if err := profile.FindOne(ctx, q).Decode(&row); err != nil {
		return err
	}
	return UpdateContactsCount(ctx, db, op.Actor, len(row.Contacts), key, version)
}
func NextContact(ctx context.Context, db *mongo.Database) (time.Time, error) {
	zero := time.Unix(0, 0)
	due := bson.M{"$max": bson.A{bson.M{"$ifNull": bson.A{"$nextAttemptAt", zero}}, bson.M{"$ifNull": bson.A{"$leaseUntil", zero}}}}
	rows, err := db.Collection(ContactOperations).Aggregate(ctx, bson.A{bson.M{"$match": bson.M{"state": "pending"}}, bson.M{"$project": bson.M{"due": due}}, bson.M{"$sort": bson.M{"due": 1}}, bson.M{"$limit": 1}})
	if err != nil {
		return time.Time{}, err
	}
	defer rows.Close(ctx)
	if !rows.Next(ctx) {
		return time.Time{}, rows.Err()
	}
	var row struct {
		Due time.Time `bson:"due"`
	}
	if err := rows.Decode(&row); err != nil {
		return time.Time{}, err
	}
	if minTime := time.Now().Add(5 * time.Second); row.Due.Before(minTime) {
		return minTime, nil
	}
	return row.Due, nil
}
