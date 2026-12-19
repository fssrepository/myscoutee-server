package service

import (
	"context"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"errors"
	"hash"
	"strconv"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-registry/registry/protocol"
	"github.com/fssrepository/myscoutee-server/go/common/measurement"
	"github.com/fssrepository/myscoutee-server/go/domain/operator/repository"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

type QualifiedMAUSnapshot struct {
	Period, WindowStart, WindowEnd string
	QualifiedMAUCount, ActionCount int64
	ActionCounts                   map[string]int64
	CommitmentHash                 string
	// Only needed by the local identity presence calculation.
	QualifiedUserIDs []string `json:"-" bson:"-"`
}

func framed(digest hash.Hash, fields ...string) {
	var size [4]byte
	for _, field := range fields {
		binary.BigEndian.PutUint32(size[:], uint32(len(field)))
		digest.Write(size[:])
		digest.Write([]byte(field))
	}
}

// The reporting window is the last 30 UTC days ending just before the next month.
func CalculateQualifiedMAU(ctx context.Context, db *mongo.Database, period string, includeUsers bool) (QualifiedMAUSnapshot, error) {
	var result QualifiedMAUSnapshot
	month, err := time.Parse("2006-01", period)
	if err != nil {
		return result, err
	}
	end := month.AddDate(0, 1, 0)
	start := end.AddDate(0, 0, -30)
	result = QualifiedMAUSnapshot{Period: period, WindowStart: util.ISO(start), WindowEnd: util.ISO(end), ActionCounts: map[string]int64{}}
	aggregate := sha256.New()
	framed(aggregate, "myscoutee-qmau-private-evidence-v1", protocol.QualifiedMAURuleset, period, result.WindowStart, result.WindowEnd)
	userDigest := sha256.New()
	days := map[int]bool{}
	counts := map[string]int64{}
	var total int64
	var current string
	finish := func() {
		if total < 2 || len(days) < 2 {
			return
		}
		result.QualifiedMAUCount++
		result.ActionCount += total
		if includeUsers {
			result.QualifiedUserIDs = append(result.QualifiedUserIDs, current)
		}
		for k, n := range counts {
			result.ActionCounts[k] += n
		}
		framed(aggregate, current, hex.EncodeToString(userDigest.Sum(nil)), strconv.FormatInt(total, 10), strconv.Itoa(len(days)))
	}
	err = repository.ReadEvidence(ctx, db, result.WindowStart, result.WindowEnd, func(e measurement.Evidence) error {
		user, source := strings.TrimSpace(e.User), strings.TrimSpace(e.Source)
		at, err := time.Parse(time.RFC3339Nano, strings.TrimSpace(e.At))
		if user == "" || source == "" || err != nil || at.Before(start) || !at.Before(end) {
			return errors.New("invalid qmau evidence")
		}
		if user != current {
			finish()
			current = user
			total = 0
			clear(days)
			clear(counts)
			userDigest.Reset()
			framed(userDigest, "myscoutee-qmau-private-user-evidence-v1", user)
		}
		days[at.UTC().YearDay()] = true
		counts[e.Action]++
		total++
		framed(userDigest, e.Action, util.ISO(at), source)
		return nil
	})
	if err != nil {
		return QualifiedMAUSnapshot{}, err
	}
	finish()
	framed(aggregate, strconv.FormatInt(result.QualifiedMAUCount, 10), strconv.FormatInt(result.ActionCount, 10))
	result.CommitmentHash = "sha256:" + hex.EncodeToString(aggregate.Sum(nil))
	return result, nil
}
