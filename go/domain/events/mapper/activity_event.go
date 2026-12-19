package mapper

import (
	"cmp"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	geo "github.com/fssrepository/myscoutee-server/go/common/util"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"math"
	"slices"
	"strings"
)

// MappingContext holds the viewer's data for one event query.
type MappingContext struct {
	Viewer                                                      bson.M
	Snapshots                                                   map[string]bson.M
	Checkout, Avatars, Membership, PendingReasons, PendingKinds map[string]string
	Watched                                                     map[string]bool
}

func cardValue(s string) *string {
	if s == "" {
		return nil
	}
	return &s
}

func DistanceMeters(viewer, row bson.M) (int, bool) {
	meters, ok := geo.HaversineMeters(viewer, row)
	if !ok {
		if row["distanceKm"] == nil {
			return 0, false
		}
		if f, ok := row["distanceKm"].(float64); ok && (math.IsNaN(f) || math.IsInf(f, 0)) {
			return 0, false
		}
		meters = max(0, detailNumber(row["distanceKm"])) * 1000
	}
	return max(0, int(int32(int64(math.Round(meters))))), true
}

func SortDistance(viewer, row bson.M) int {
	if meters, ok := DistanceMeters(viewer, row); ok {
		return meters
	}
	return math.MaxInt32
}
func ListNumber(row bson.M, key string) float64 { return detailNumber(row[key]) }
func cardMemberIDs(raw any) []string {
	if ids, ok := raw.([]string); ok {
		return util.DistinctIDs(ids)
	}
	return util.DistinctIDs(accounts.ProfileStrings(raw))
}

func cardRoster(snapshot bson.M, d *dto.EventDetail) {
	if snapshot != nil {
		d.AdminIDs = cardMemberIDs(snapshot["admins"])
		if snapshot["capacityTotal"] != nil {
			d.CapacityTotal = accounts.Count(snapshot["capacityTotal"])
		}
		d.AcceptedMemberUserIDs = cardMemberIDs(snapshot["acceptedMemberUserIds"])
		d.PendingMemberUserIDs = cardMemberIDs(snapshot["pendingMemberUserIds"])
		d.InvitedMemberUserIDs = cardMemberIDs(snapshot["invitedMemberUserIds"])
		d.PendingRequestMemberUserIDs = cardMemberIDs(snapshot["pendingRequestMemberUserIds"])
		d.AcceptedMembers = accounts.Count(snapshot["acceptedMembers"])
		d.PendingMembers = accounts.Count(snapshot["pendingMembers"])
	} else {
		d.AcceptedMemberUserIDs = util.DistinctIDs(d.AcceptedMemberUserIDs)
		d.PendingMemberUserIDs = util.DistinctIDs(d.PendingMemberUserIDs)
		d.InvitedMemberUserIDs = util.DistinctIDs(d.InvitedMemberUserIDs)
		d.PendingRequestMemberUserIDs = util.DistinctIDs(d.PendingRequestMemberUserIDs)
		d.AcceptedMembers = max(d.AcceptedMembers, len(d.AcceptedMemberUserIDs))
		d.PendingMembers = max(d.PendingMembers, len(d.PendingMemberUserIDs))
	}
	if !d.Full {
		if d.SlotsEnabled && !d.Generated {
			d.Full = true
			for _, slot := range d.UpcomingSlots {
				if value(slot.CapacityTotal) <= 0 || value(slot.AcceptedMembers) < value(slot.CapacityTotal) {
					d.Full = false
					break
				}
			}
		} else {
			d.Full = d.CapacityTotal > 0 && d.AcceptedMembers >= d.CapacityTotal
		}
	}
	d.CapacityTotal = max(d.AcceptedMembers, d.CapacityTotal)
}

func (c MappingContext) Event(row bson.M) (*dto.Event, error) {
	text := func(key string) string { s, _ := row[key].(string); return strings.TrimSpace(s) }
	d, err := EventDetail(row, false, text("status"), row["full"] == true)
	if err != nil {
		return nil, err
	}
	if text("eventType") == "" && d.ParentEventID != "" {
		d.EventType = "slot"
	}
	organizer := cmp.Or(text("organizerUserId"), d.CreatorUserID)
	viewer, _ := c.Viewer["userId"].(string)
	viewer = strings.TrimSpace(viewer)
	meters, _ := DistanceMeters(c.Viewer, row)
	snapshot := c.Snapshots[d.ID]
	cardRoster(snapshot, d)
	membership := strings.TrimSpace(c.Membership[d.ID])
	if membership != "accepted" && membership != "pending" && membership != "invited" {
		membership = "none"
		if snapshot != nil && viewer != "" {
			switch {
			case slices.Contains(d.AcceptedMemberUserIDs, viewer):
				membership = "accepted"
			case slices.Contains(d.PendingMemberUserIDs, viewer):
				membership = "pending"
			case slices.Contains(d.InvitedMemberUserIDs, viewer):
				membership = "invited"
			}
		}
	}
	reason := c.PendingReasons[d.ID]
	if strings.TrimSpace(reason) == "" {
		reason = ""
		if snapshot != nil && viewer != "" {
			switch kind := c.PendingKinds[d.ID]; kind {
			case "approval", "waitlist", "payment":
				reason = kind
			case "join":
				if d.Pricing != nil && (d.Pricing.Enabled == nil || *d.Pricing.Enabled) {
					reason = "payment"
				}
			}
		}
	}
	checkout := c.Checkout[d.ID]
	switch checkout {
	case "succeeded", "pending", "deleted", "failed":
	default:
		checkout = ""
	}
	cancelled := text("cancelledAtIso") != ""
	var moderation *string
	if s, ok := row["moderationStatus"].(string); ok {
		moderation = &s
	}
	return &dto.Event{
		ID:                          cardValue(d.ID),
		UserID:                      cardValue(d.UserID),
		Status:                      d.Status,
		AdminIDs:                    d.AdminIDs,
		Title:                       d.Title,
		Subtitle:                    d.Subtitle,
		Timeframe:                   d.Timeframe,
		Inviter:                     d.Inviter,
		Activity:                    d.Activity,
		CreatorUserID:               cardValue(d.CreatorUserID),
		CreatorName:                 d.CreatorName,
		CreatorInitials:             d.CreatorInitials,
		CreatorAvatarURL:            strings.TrimSpace(c.Avatars[organizer]),
		CreatorCity:                 d.CreatorCity,
		OrganizerUserID:             cardValue(organizer),
		Visibility:                  d.Visibility,
		StartAtISO:                  cardValue(d.StartAtISO),
		EndAtISO:                    cardValue(d.EndAtISO),
		DistanceKm:                  float64(meters) / 1000,
		ImageURL:                    d.ImageURL,
		Location:                    d.Location,
		CapacityMin:                 d.CapacityMin,
		CapacityMax:                 d.CapacityMax,
		CapacityTotal:               d.CapacityTotal,
		Full:                        d.Full,
		EventType:                   d.EventType,
		Mode:                        d.Mode,
		CurrentStage:                d.CurrentStage,
		Ticketing:                   d.Ticketing,
		Pricing:                     d.Pricing,
		PoliciesEnabled:             d.PoliciesEnabled,
		Policies:                    d.Policies,
		SlotsEnabled:                d.SlotsEnabled,
		SlotTemplates:               d.SlotTemplates,
		NextSlot:                    d.NextSlot,
		UpcomingSlots:               d.UpcomingSlots,
		SubEventsEnabled:            d.SubEventsEnabled,
		SubEventDefinitions:         d.SubEventDefinitions,
		SubEvents:                   d.SubEvents,
		AcceptedMembers:             d.AcceptedMembers,
		PendingMembers:              d.PendingMembers,
		AcceptedMemberUserIDs:       d.AcceptedMemberUserIDs,
		PendingMemberUserIDs:        d.PendingMemberUserIDs,
		InvitedMemberUserIDs:        d.InvitedMemberUserIDs,
		PendingRequestMemberUserIDs: d.PendingRequestMemberUserIDs,
		PendingReason:               cardValue(reason),
		CurrentUserMembershipStatus: membership,
		ApprovalRequired:            d.ApprovalRequired,
		CheckoutResultState:         cardValue(checkout),
		Boost:                       d.Boost,
		Watched:                     c.Watched[d.ID],
		SourceLink:                  d.SourceLink,
		ModerationStatus:            moderation,
		PaymentDeadlineHours:        d.PaymentDeadlineHours,
		PaymentDeadlineEnabled:      d.PaymentDeadlineEnabled,
		Cancelled:                   cancelled,
		CancellationRefundsPending:  cancelled && row["cancellationRefundsComplete"] != true,
		CanCancelForFullRefund:      viewer != "" && slices.Contains(accounts.ProfileStrings(row["refundEligibleUserIds"]), viewer),
		CampaignID:                  d.CampaignID,
	}, nil
}
