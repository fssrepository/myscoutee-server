package service

import (
	"context"
	"encoding/base64"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"slices"
	"strings"
	"time"
	"unicode/utf8"
)

func calendarHeld(status string) bool {
	return status == "under-review" || status == "blocked" || status == "rejected"
}
func calendarActive(row bson.M) bool {
	return StoredStatus(row) == "A" && memberText(row, "cancelledAtIso") == "" && !calendarHeld(memberText(row, "moderationStatus"))
}
func ExportCalendar(ctx context.Context, db *mongo.Database, user bson.M, now time.Time) (string, error) {
	records, err := calendarItems(ctx, db, user, now)
	if err != nil {
		return "", err
	}
	return renderCalendar(memberText(user, "userId"), records, now), nil
}

func calendarEscape(s string) string {
	s = strings.ReplaceAll(s, "\r\n", "\n")
	var out strings.Builder
	for _, c := range s {
		switch c {
		case '\r', '\n':
			out.WriteString("\\n")
		case '\\', ';', ',':
			out.WriteByte('\\')
			out.WriteRune(c)
		default:
			if c == '\t' || c >= 32 && c != 127 {
				out.WriteRune(c)
			}
		}
	}
	return out.String()
}

// RFC 5545 counts the continuation space in the 75-byte limit.
func calendarLine(out *strings.Builder, line string) {
	n := 0
	for _, c := range line {
		size := utf8.RuneLen(c)
		if n+size > 75 {
			out.WriteString("\r\n ")
			n = 1
		}
		out.WriteRune(c)
		n += size
	}
	out.WriteString("\r\n")
}

func renderCalendar(actor string, records []dto.Event, now time.Time) string {
	type entry struct {
		id, title, location string
		start, end          time.Time
	}
	var items []entry
	seen := map[string]bool{}
	for _, event := range records {
		id := listParam(event.ID)
		owner := actor == listParam(event.CreatorUserID) || actor == listParam(event.OrganizerUserID)
		if event.Status != "A" || event.Cancelled || calendarHeld(listParam(event.ModerationStatus)) || !owner && event.CurrentUserMembershipStatus != "accepted" || id == "" || seen[id] {
			continue
		}
		start, end := util.ParseInstant(listParam(event.StartAtISO)), util.ParseInstant(listParam(event.EndAtISO))
		if start == nil || end == nil || !end.After(*start) || !end.After(now) {
			continue
		}
		seen[id] = true
		items = append(items, entry{id, event.Title, event.Location, *start, *end})
	}
	if len(items) == 0 {
		return ""
	}
	slices.SortStableFunc(items, func(a, b entry) int { return a.start.Compare(b.start) })
	var out strings.Builder
	lines := func(values ...string) {
		for _, s := range values {
			calendarLine(&out, s)
		}
	}
	lines("BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//MyScoutee//Calendar Export//EN", "CALSCALE:GREGORIAN")
	const layout = "20060102T150405Z"
	stamp := now.UTC().Format(layout)
	for _, item := range items {
		uid := base64.RawURLEncoding.EncodeToString([]byte("myscoutee:event:" + item.id))
		title := calendarEscape(item.title)
		lines("BEGIN:VEVENT", "UID:"+uid+"@myscoutee", "DTSTAMP:"+stamp, "DTSTART:"+item.start.UTC().Format(layout), "DTEND:"+item.end.UTC().Format(layout),
			"SUMMARY:"+title, "LOCATION:"+calendarEscape(item.location), "STATUS:CONFIRMED", "BEGIN:VALARM", "ACTION:DISPLAY", "TRIGGER:PT0S", "DESCRIPTION:"+title, "END:VALARM", "END:VEVENT")
	}
	lines("END:VCALENDAR")
	return out.String()
}
