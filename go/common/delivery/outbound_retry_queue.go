package delivery

import (
	"context"
	"errors"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
)

type JobRun struct {
	RuleKey      string  `bson:"ruleKey"`
	GroupID      *string `bson:"groupId"`
	StartedAtISO string  `bson:"startedAtIso"`
}

type OutboundRetryTask struct {
	ID             string     `bson:"_id"`
	Operation      string     `bson:"operation"`
	Request        bson.M     `bson:"request"`
	Jobs           []JobRun   `bson:"jobs"`
	Status         string     `bson:"status"`
	AttemptCount   int        `bson:"attemptCount"`
	NextAttemptAt  *time.Time `bson:"nextAttemptAt"`
	Claim          string     `bson:"claim"`
	LastError      string     `bson:"lastError"`
	FinishedAt     *time.Time `bson:"finishedAt"`
	ReportAttempts int        `bson:"reportAttempts"`
	ReportAt       *time.Time `bson:"reportAt"`
	ReportClaim    string     `bson:"reportClaim"`
}

const MaxAttempts = 3

type Deferred time.Duration

func (d Deferred) Error() string { return "delivery deferred" }

var PermanentFailure = errors.New("permanent delivery failure")

type Handler func(context.Context, *OutboundRetryTask) error
type OutboundRetryQueue struct {
	collection   *mongo.Collection
	operation    string
	delay        time.Duration
	send, report Handler
}

func (q *OutboundRetryQueue) Contains(ctx context.Context, id string) (bool, error) {
	err := q.collection.FindOne(ctx, bson.M{"_id": id}, options.FindOne().SetProjection(bson.M{"_id": 1})).Err()
	if errors.Is(err, mongo.ErrNoDocuments) {
		return false, nil
	}
	return err == nil, err
}

func (q *OutboundRetryQueue) StartOriginal(ctx context.Context, id string, request bson.M, jobs []JobRun, now time.Time) (bool, error) {
	_, err := q.collection.InsertOne(ctx, bson.M{"_id": id, "operation": q.operation, "request": request, "jobs": jobs, "status": "running", "attemptCount": 1, "nextAttemptAt": now.Add(120 * time.Second), "claim": "original", "reportAttempts": 0})
	if mongo.IsDuplicateKeyError(err) {
		return false, nil
	}
	return err == nil, err
}

func original(id string) bson.M { return bson.M{"_id": id, "status": "running", "claim": "original"} }
func (q *OutboundRetryQueue) OriginalSucceeded(ctx context.Context, id string, now time.Time) error {
	_, err := q.collection.UpdateOne(ctx, original(id), bson.M{"$set": bson.M{"status": "completed", "finishedAt": now}, "$unset": bson.M{"nextAttemptAt": "", "claim": ""}})
	return err
}

func failureCode(err error) any {
	if err == nil {
		return nil
	}
	if errors.Is(err, PermanentFailure) {
		return "PermanentFailure"
	}
	var d Deferred
	if errors.As(err, &d) {
		return "Deferred"
	}
	return "IllegalStateException"
}

func (q *OutboundRetryQueue) next(attempts int, now time.Time, err error) *time.Time {
	if err == nil || attempts >= MaxAttempts || errors.Is(err, PermanentFailure) {
		return nil
	}
	deadline := now.Add(q.delay << (attempts - 1))
	return &deadline
}

func (q *OutboundRetryQueue) Failed(ctx context.Context, id string, request bson.M, jobs []JobRun, failure error, now time.Time, attempts int) error {
	if attempts < 1 || attempts > MaxAttempts || id == "" || request == nil {
		return errors.New("invalid retry request")
	}
	next := q.next(attempts, now, failure)
	status := "retry"
	if next == nil {
		status = "failed"
	}
	insert := bson.M{"operation": q.operation, "request": request, "jobs": jobs, "status": status, "attemptCount": attempts, "reportAttempts": 0, "nextAttemptAt": next, "lastError": failureCode(failure)}
	if _, err := q.collection.UpdateOne(ctx, bson.M{"_id": id}, bson.M{"$setOnInsert": insert}, options.UpdateOne().SetUpsert(true)); err != nil {
		return err
	}
	_, err := q.collection.UpdateOne(ctx, original(id), bson.M{"$set": bson.M{"status": status, "nextAttemptAt": next, "lastError": failureCode(failure)}, "$unset": bson.M{"claim": ""}})
	return err
}

func (q *OutboundRetryQueue) claim(ctx context.Context, now time.Time) (*OutboundRetryTask, error) {
	expired := bson.M{"operation": q.operation, "status": "running", "nextAttemptAt": bson.M{"$lte": now}, "attemptCount": bson.M{"$gte": MaxAttempts}}
	if _, err := q.collection.UpdateMany(ctx, expired, bson.M{"$set": bson.M{"status": "failed", "lastError": "OutcomeUnknown", "finishedAt": now, "reportAt": now, "reportAttempts": 0}, "$unset": bson.M{"nextAttemptAt": "", "claim": ""}}); err != nil {
		return nil, err
	}
	reports := bson.M{"operation": q.operation, "reportAt": bson.M{"$lte": now}, "reportAttempts": bson.M{"$gte": MaxAttempts}, "reportClaim": bson.M{"$ne": nil}}
	if _, err := q.collection.UpdateMany(ctx, reports, bson.M{"$set": bson.M{"lastReportError": "OutcomeUnknown"}, "$unset": bson.M{"reportAt": "", "reportClaim": ""}}); err != nil {
		return nil, err
	}
	due := bson.M{"operation": q.operation, "status": bson.M{"$in": bson.A{"retry", "running"}}, "nextAttemptAt": bson.M{"$lte": now}, "attemptCount": bson.M{"$lt": MaxAttempts}}
	update := bson.M{"$set": bson.M{"status": "running", "claim": util.UUID(), "nextAttemptAt": now.Add(120 * time.Second)}, "$inc": bson.M{"attemptCount": 1}}
	return q.acquire(ctx, due, update, "nextAttemptAt")
}

func (q *OutboundRetryQueue) acquire(ctx context.Context, due, update bson.M, field string) (*OutboundRetryTask, error) {
	opt := options.FindOneAndUpdate().SetSort(bson.D{{Key: field, Value: 1}, {Key: "_id", Value: 1}}).SetReturnDocument(options.After)
	return store.One[OutboundRetryTask](q.collection.FindOneAndUpdate(ctx, due, update, opt))
}

func (q *OutboundRetryQueue) claimReport(ctx context.Context, now time.Time, id string) (*OutboundRetryTask, error) {
	due := bson.M{"operation": q.operation, "reportAt": bson.M{"$ne": nil, "$lte": now}, "reportAttempts": bson.M{"$lt": MaxAttempts}}
	if id != "" {
		due["_id"] = id
	}
	return q.acquire(ctx, due, bson.M{"$set": bson.M{"reportClaim": util.UUID(), "reportAt": now.Add(120 * time.Second)}, "$inc": bson.M{"reportAttempts": 1}}, "reportAt")
}

func (q *OutboundRetryQueue) execute(ctx context.Context, task *OutboundRetryTask) error {
	if task.ReportClaim != "" {
		return q.completeReport(ctx, task)
	}
	failure := q.send(ctx, task)
	now := time.Now()
	next := q.next(task.AttemptCount, now, failure)
	var delay Deferred
	deferred := errors.As(failure, &delay)
	if deferred {
		at := now.Add(time.Duration(delay))
		next = &at
	}
	status := "completed"
	if next != nil {
		status = "retry"
	} else if failure != nil {
		status = "failed"
	}
	fields := bson.M{"status": status, "lastError": failureCode(failure), "finishedAt": now}
	unset := bson.M{"claim": ""}
	update := bson.M{"$set": fields, "$unset": unset}
	if deferred {
		update["$inc"] = bson.M{"attemptCount": -1}
	} else {
		fields["reportAt"] = now
		fields["reportAttempts"] = 0
		unset["reportClaim"] = ""
	}
	if next == nil {
		unset["nextAttemptAt"] = ""
	} else {
		fields["nextAttemptAt"] = *next
	}
	result, err := q.collection.UpdateOne(ctx, bson.M{"_id": task.ID, "status": "running", "claim": task.Claim}, update)
	if err != nil || result.MatchedCount == 0 || deferred {
		return err
	}
	report, err := q.claimReport(ctx, now, task.ID)
	if report == nil {
		return err
	}
	return q.completeReport(ctx, report)
}

func (q *OutboundRetryQueue) completeReport(ctx context.Context, task *OutboundRetryTask) error {
	failure := q.report(ctx, task)
	fields := bson.M{"lastReportError": failureCode(failure)}
	unset := bson.M{"reportClaim": ""}
	if next := q.next(task.ReportAttempts, time.Now(), failure); next != nil {
		fields["reportAt"] = *next
	} else {
		unset["reportAt"] = ""
	}
	_, err := q.collection.UpdateOne(ctx, bson.M{"_id": task.ID, "reportClaim": task.ReportClaim}, bson.M{"$set": fields, "$unset": unset})
	return err
}

func (q *OutboundRetryQueue) nextDue(ctx context.Context) (time.Time, error) {
	var first time.Time
	for _, field := range []string{"nextAttemptAt", "reportAt"} {
		query := bson.M{"operation": q.operation, field: bson.M{"$ne": nil}}
		if field == "nextAttemptAt" {
			query["status"] = bson.M{"$in": bson.A{"retry", "running"}}
		}
		result, err := store.One[OutboundRetryTask](q.collection.FindOne(ctx, query, options.FindOne().SetProjection(bson.M{field: 1}).SetSort(bson.D{{Key: field, Value: 1}, {Key: "_id", Value: 1}})))
		if err != nil {
			return time.Time{}, err
		}
		if result == nil {
			continue
		}
		next := result.NextAttemptAt
		if field == "reportAt" {
			next = result.ReportAt
		}
		if next != nil && (first.IsZero() || next.Before(first)) {
			first = *next
		}
	}
	return first, nil
}
