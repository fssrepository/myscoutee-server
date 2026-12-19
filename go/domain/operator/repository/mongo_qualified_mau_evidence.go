package repository

import (
	"context"
	"github.com/fssrepository/myscoutee-server/go/common/measurement"
	accounts "github.com/fssrepository/myscoutee-server/go/domain/accounts/service/measurement"
	ratings "github.com/fssrepository/myscoutee-server/go/domain/affinity/service/measurement"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/service/measurement"
	chat "github.com/fssrepository/myscoutee-server/go/domain/chat/service/measurement"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service/measurement"
	feedback "github.com/fssrepository/myscoutee-server/go/domain/feedback/service/measurement"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

// Merge the six sorted streams without materializing a month's activity.
// Earlier sources break ties. A user's evidence can span consecutive batches.
func ReadEvidence(ctx context.Context, db *mongo.Database, start, end string, consume func(measurement.Evidence) error) error {
	window := bson.M{"$gte": start, "$lt": end}
	sources := [...]measurement.Source{ratings.Rates(window), events.Joins(window), chat.Messages(window), events.Hosts(window), assets.Bookings(window), feedback.Attendance(window)}
	var heads [len(sources)]measurement.Evidence
	var cursors [len(sources)]*mongo.Cursor
	advance := func(i int) error {
		cur := cursors[i]
		if !cur.Next(ctx) {
			cursors[i] = nil
			return cur.Err()
		}
		heads[i] = measurement.Evidence{}
		return cur.Decode(&heads[i])
	}
	for i, s := range sources {
		cur, err := s.Open(ctx, db)
		if err != nil {
			return err
		}
		defer cur.Close(ctx)
		cursors[i] = cur
		if err := advance(i); err != nil {
			return err
		}
	}
	batch := make([]measurement.Evidence, 0, measurement.BatchSize)
	for {
		next := -1
		for i, cur := range cursors {
			if cur != nil && (next < 0 || heads[i].Before(heads[next])) {
				next = i
			}
		}
		if next >= 0 {
			batch = append(batch, heads[next])
			if err := advance(next); err != nil {
				return err
			}
			if len(batch) < cap(batch) {
				continue
			}
		}
		if len(batch) != 0 {
			allowed, err := accounts.Eligible(ctx, db, batch)
			if err != nil {
				return err
			}
			verified, err := feedback.Verified(ctx, db, batch)
			if err != nil {
				return err
			}
			for _, row := range batch {
				if !allowed[row.User] || row.Action == "verified-attendance" && !verified[[2]string{row.Event, row.User}] {
					continue
				}
				if err := consume(row); err != nil {
					return err
				}
			}
			batch = batch[:0]
		}
		if next < 0 {
			return nil
		}
	}
}
