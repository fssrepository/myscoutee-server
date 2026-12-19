package service

import (
	"strconv"
	"strings"
	"time"

	"github.com/robfig/cron/v3"
)

// Spring evaluates L, W and # in the campaign's local calendar. Let the
// existing scheduler choose times and skip entire days that fail a qualifier.
func nextCronAfter(expr string, zone *time.Location, after time.Time) time.Time {
	fields := strings.Fields(strings.ToUpper(expr))
	dom, nth, lastWeekday := "", 0, false
	if len(fields) == 6 {
		if strings.HasPrefix(fields[3], "L") || strings.HasSuffix(fields[3], "W") {
			dom, fields[3] = fields[3], "*"
		}
		dow := fields[5]
		if base, n, ok := strings.Cut(dow, "#"); ok {
			nth, _ = strconv.Atoi(n)
			if nth < 1 || nth > 5 {
				return time.Time{}
			}
			dow = base
		} else if strings.HasSuffix(dow, "L") {
			lastWeekday = true
			dow = strings.TrimSuffix(dow, "L")
		}
		days := strings.Split(dow, ",")
		for i, day := range days {
			if day == "7" {
				days[i] = "0"
			} else if strings.HasSuffix(day, "-7") {
				days[i] = strings.TrimSuffix(day, "7") + "6,0"
			}
		}
		fields[5] = strings.Join(days, ",")
		expr = strings.Join(fields, " ")
	}
	schedule, err := cron.NewParser(cron.Second | cron.Minute | cron.Hour | cron.Dom | cron.Month | cron.Dow | cron.Descriptor).Parse(expr)
	if err != nil {
		return time.Time{}
	}
	spec, ok := schedule.(*cron.SpecSchedule)
	if !ok {
		return time.Time{}
	}
	// Spring requires both day fields to match. robfig selects AND when the wildcard bit is set.
	spec.Dom |= 1 << 63
	spec.Location = zone
	next := spec.Next(after.UTC())
	if dom == "" && nth == 0 && !lastWeekday {
		return next
	}
	for limit := after.AddDate(5, 0, 0); !next.IsZero() && next.Before(limit); {
		local := next.In(zone)
		y, m, d := local.Date()
		last := time.Date(y, m+1, 0, 12, 0, 0, 0, zone).Day()
		if (nth == 0 || (d-1)/7+1 == nth) && (!lastWeekday || d+7 > last) && (dom == "" || d == campaignMonthDay(dom, local, last)) {
			return next
		}
		next = spec.Next(time.Date(y, m, d+1, 0, 0, 0, 0, zone).Add(-time.Second)).UTC()
	}
	return time.Time{}
}

func campaignMonthDay(field string, local time.Time, last int) int {
	if field == "L" {
		return last
	}
	if n, ok := strings.CutPrefix(field, "L-"); ok {
		offset, err := strconv.Atoi(n)
		if err != nil || offset <= 0 {
			return 0
		}
		return last - offset
	}
	day := last
	if field != "LW" {
		n, err := strconv.Atoi(strings.TrimSuffix(field, "W"))
		if err != nil || n < 1 || n > last {
			return 0
		}
		day = n
	}
	switch time.Date(local.Year(), local.Month(), day, 12, 0, 0, 0, local.Location()).Weekday() {
	case time.Saturday:
		if day == 1 {
			return 3
		}
		return day - 1
	case time.Sunday:
		if field == "LW" {
			return day - 2
		}
		return day + 1
	}
	return day
}
