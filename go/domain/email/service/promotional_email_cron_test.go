package service

import (
	"testing"
	"time"
)

func TestSpringCampaignCalendar(t *testing.T) {
	start := time.Date(2025, 2, 1, 0, 0, 0, 0, time.UTC)
	for days, day := range map[string]int{"L * *": 28, "LW * *": 28, "1W * *": 3, "* * MON#2": 10, "* * 7": 2, "10 * MON": 10, "* * 5L": 28} {
		next := nextCronAfter("0 0 9 "+days, time.UTC, start)
		if !next.Equal(time.Date(2025, 2, day, 9, 0, 0, 0, time.UTC)) {
			t.Errorf("%s returned %v", days, next)
		}
	}
}
