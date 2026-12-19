package mapper

import (
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/dto"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"math"
	"strings"
)

type detailFields struct {
	LocationCoordinates  *shared.LocationCoordinates      `bson:"locationCoordinates"`
	Pricing              *shared.PricingConfig            `bson:"pricing"`
	Policies             []shared.PolicyItem              `bson:"policies"`
	SlotTemplates        []shared.EventSlotTemplate       `bson:"slotTemplates"`
	UpcomingSlots        []shared.EventSlotOccurrence     `bson:"upcomingSlots"`
	SubEventDefinitions  []shared.SubEventDefinition      `bson:"subEventDefinitions"`
	MingleConfiguration  *shared.MingleConfiguration      `bson:"mingleConfiguration"`
	CurrentStage         *shared.TournamentCurrentStage   `bson:"currentStage"`
	ImageURLs            []string                         `bson:"imageUrls"`
	ImageDetails         map[string]media.ImageDetailsDTO `bson:"imageDetails"`
	PaymentDeadlineHours *int                             `bson:"paymentDeadlineHours"`
	CampaignID           *string                          `bson:"campaignId"`
}

func detailNumber(v any) float64 {
	switch x := v.(type) {
	case int32:
		return float64(x)
	case int64:
		return float64(x)
	case int:
		return float64(x)
	case float64:
		if !math.IsNaN(x) && !math.IsInf(x, 0) {
			return x
		}
	}
	return 0
}

func runtimeActivity(row bson.M) int {
	pending := 0
	items, _ := row["subEvents"].(bson.A)
	for _, raw := range items {
		item, _ := raw.(bson.M)
		if item["optional"] == true {
			pending += accounts.Count(item["membersPending"])
		}
		pending += accounts.Count(item["carsPending"]) + accounts.Count(item["accommodationPending"]) + accounts.Count(item["suppliesPending"])
	}
	return max(accounts.Count(row["activity"]), pending)
}

func EventMode(value string) string {
	switch strings.ToLower(strings.TrimSpace(value)) {
	case "mingle":
		return "Mingle"
	case "tournament":
		return "Tournament"
	}
	return "Casual"
}
func EventDetail(row bson.M, admin bool, status string, full bool) (*dto.EventDetail, error) {
	text := func(key string) string { v, _ := row[key].(string); return strings.TrimSpace(v) }
	optional := func(key string) *string {
		v := text(key)
		if v == "" {
			return nil
		}
		return &v
	}
	nullableCount := func(key string) *int {
		if row[key] == nil {
			return nil
		}
		v := accounts.Count(row[key])
		return &v
	}
	var nested detailFields
	fields := bson.M{}
	for _, key := range []string{"locationCoordinates", "pricing", "policies", "slotTemplates", "upcomingSlots", "subEventDefinitions", "mingleConfiguration", "currentStage", "imageUrls", "imageDetails", "paymentDeadlineHours", "campaignId"} {
		fields[key] = row[key]
	}
	encoded, err := bson.Marshal(fields)
	if err != nil {
		return nil, err
	}
	if err = bson.Unmarshal(encoded, &nested); err != nil {
		return nil, err
	}
	if point := nested.LocationCoordinates; point != nil && (point.Latitude == nil || point.Longitude == nil) {
		nested.LocationCoordinates = nil
	}
	if nested.Policies == nil {
		nested.Policies = []shared.PolicyItem{}
	}
	if nested.SlotTemplates == nil {
		nested.SlotTemplates = []shared.EventSlotTemplate{}
	}
	for i := range nested.SlotTemplates {
		if nested.SlotTemplates[i].SubEventDefinitions == nil {
			nested.SlotTemplates[i].SubEventDefinitions = []shared.SubEventDefinition{}
		}
	}
	if nested.SubEventDefinitions == nil {
		nested.SubEventDefinitions = []shared.SubEventDefinition{}
	}
	var next *shared.EventSlotOccurrence
	if nested.UpcomingSlots == nil {
		nested.UpcomingSlots = []shared.EventSlotOccurrence{}
	}
	if len(nested.UpcomingSlots) > 0 {
		next = &nested.UpcomingSlots[0]
	}
	sub, _ := row["subEvents"].(bson.A)
	items := make([]shared.SubEventItem, 0, len(sub))
	for _, raw := range sub {
		if s, ok := raw.(bson.M); ok {
			item, err := SubEventItem(s)
			if err != nil {
				return nil, err
			}
			items = append(items, item)
		}
	}
	kind := "events"
	if admin {
		kind = "hosting"
	}
	var distance *float64
	if row["distanceKm"] != nil {
		v := max(0, detailNumber(row["distanceKm"]))
		distance = &v
	}
	eventType := text("eventType")
	if eventType == "" {
		eventType = "main"
		if row["generated"] == true {
			eventType = "slot"
		}
	}
	mode := EventMode(text("mode"))
	images := nested.ImageURLs
	if images == nil {
		images = []string{}
		if url := text("imageUrl"); url != "" {
			images = append(images, url)
		}
	}
	hours := 4
	if nested.PaymentDeadlineHours != nil {
		hours = *nested.PaymentDeadlineHours
	}
	return &dto.EventDetail{
		SyncKey:                     text("syncKey"),
		ID:                          text("sourceId"),
		UserID:                      text("ownerUserId"),
		Type:                        kind,
		Status:                      status,
		StatusBeforeSuppression:     text("statusBeforeSuppression"),
		AdminIDs:                    accounts.ProfileStrings(row["admins"]),
		Avatar:                      text("avatar"),
		Title:                       text("title"),
		Subtitle:                    text("subtitle"),
		Timeframe:                   text("timeframe"),
		Inviter:                     optional("inviter"),
		Unread:                      accounts.Count(row["unread"]),
		Activity:                    runtimeActivity(row),
		TrashedAtISO:                optional("trashedAtIso"),
		CreatorUserID:               text("creatorUserId"),
		CreatorName:                 text("creatorName"),
		CreatorInitials:             text("creatorInitials"),
		CreatorGender:               text("creatorGender"),
		CreatorCity:                 text("creatorCity"),
		Visibility:                  text("visibility"),
		BlindMode:                   text("blindMode"),
		StartAtISO:                  text("startAtIso"),
		EndAtISO:                    text("endAtIso"),
		DistanceKm:                  distance,
		ImageURL:                    text("imageUrl"),
		SourceLink:                  text("sourceLink"),
		Location:                    text("location"),
		LocationCoordinates:         nested.LocationCoordinates,
		CapacityMin:                 nullableCount("capacityMin"),
		CapacityMax:                 nullableCount("capacityMax"),
		CapacityTotal:               accounts.Count(row["capacityTotal"]),
		CapacityTotalActual:         accounts.Count(row["capacityTotal"]),
		Full:                        full,
		AutoInviter:                 row["autoInviter"] == true,
		Frequency:                   text("frequency"),
		Ticketing:                   row["ticketing"] == true,
		ApprovalRequired:            row["approvalRequired"] == true,
		Pricing:                     nested.Pricing,
		PoliciesEnabled:             row["policiesEnabled"] == true,
		Policies:                    nested.Policies,
		SlotsEnabled:                row["slotsEnabled"] == true,
		SlotTemplates:               nested.SlotTemplates,
		ParentEventID:               text("parentEventId"),
		SlotTemplateID:              text("slotTemplateId"),
		Generated:                   row["generated"] == true,
		EventType:                   eventType,
		NextSlot:                    next,
		UpcomingSlots:               nested.UpcomingSlots,
		AcceptedMembers:             accounts.Count(row["acceptedMembers"]),
		PendingMembers:              accounts.Count(row["pendingMembers"]),
		AcceptedMemberUserIDs:       accounts.ProfileStrings(row["acceptedMemberUserIds"]),
		PendingMemberUserIDs:        accounts.ProfileStrings(row["pendingMemberUserIds"]),
		InvitedMemberUserIDs:        accounts.ProfileStrings(row["invitedMemberUserIds"]),
		PendingRequestMemberUserIDs: accounts.ProfileStrings(row["pendingRequestMemberUserIds"]),
		Topics:                      accounts.ProfileStrings(row["topics"]),
		SubEventsEnabled:            row["subEventsEnabled"] != false,
		SubEventDefinitions:         nested.SubEventDefinitions,
		SubEvents:                   items,
		Mode:                        mode,
		MingleConfiguration:         nested.MingleConfiguration,
		CurrentStage:                nested.CurrentStage,
		Rating:                      detailNumber(row["rating"]),
		Boost:                       detailNumber(row["boost"]),
		Affinity:                    detailNumber(row["affinity"]),
		ImageURLs:                   images,
		ImageDetails:                nested.ImageDetails,
		PaymentDeadlineHours:        hours,
		PaymentDeadlineEnabled:      row["paymentDeadlineEnabled"] != false,
		CampaignID:                  nested.CampaignID,
	}, nil
}
