package dto

import (
	"bytes"
	"go.mongodb.org/mongo-driver/v2/bson"
)

// Document serializes typed input with the same nested maps used for MongoDB reads.
func Document(request any) (bson.M, error) {
	encoded, err := bson.Marshal(request)
	if err != nil {
		return nil, err
	}
	decoder := bson.NewDecoder(bson.NewDocumentReader(bytes.NewReader(encoded)))
	decoder.DefaultDocumentM()
	var fields bson.M
	err = decoder.Decode(&fields)
	return fields, err
}

type PricingAction struct {
	Kind  *string  `json:"kind" bson:"kind"`
	Value *float64 `json:"value" bson:"value"`
}

type PricingSlotOverride struct {
	ID       *string  `json:"id" bson:"id"`
	SlotID   *string  `json:"slotId" bson:"slotId"`
	Label    *string  `json:"label" bson:"label"`
	StartAt  *string  `json:"startAt" bson:"startAt"`
	EndAt    *string  `json:"endAt" bson:"endAt"`
	Price    *float64 `json:"price" bson:"price"`
	Currency *string  `json:"currency" bson:"currency"`
}

type PricingQuantityRule struct {
	ID          *string        `json:"id" bson:"id"`
	MinQuantity *int32         `json:"minQuantity" bson:"minQuantity"`
	Action      *PricingAction `json:"action" bson:"action"`
}

type PricingDemandRule struct {
	ID                    *string        `json:"id" bson:"id"`
	Operator              *string        `json:"operator" bson:"operator"`
	CapacityFilledPercent *int32         `json:"capacityFilledPercent" bson:"capacityFilledPercent"`
	Action                *PricingAction `json:"action" bson:"action"`
	AppliesTo             *string        `json:"appliesTo" bson:"appliesTo"`
	SlotIDs               []string       `json:"slotIds" bson:"slotIds"`
}

type PricingTimeRule struct {
	ID                *string        `json:"id" bson:"id"`
	Trigger           *string        `json:"trigger" bson:"trigger"`
	OffsetValue       *int32         `json:"offsetValue" bson:"offsetValue"`
	SpecificDateStart *string        `json:"specificDateStart" bson:"specificDateStart"`
	SpecificDateEnd   *string        `json:"specificDateEnd" bson:"specificDateEnd"`
	Action            *PricingAction `json:"action" bson:"action"`
	AppliesTo         *string        `json:"appliesTo" bson:"appliesTo"`
	SlotIDs           []string       `json:"slotIds" bson:"slotIds"`
}

type PricingCancellationRule struct {
	ID          *string  `json:"id" bson:"id"`
	OffsetUnit  *string  `json:"offsetUnit" bson:"offsetUnit"`
	OffsetValue *int32   `json:"offsetValue" bson:"offsetValue"`
	RefundKind  *string  `json:"refundKind" bson:"refundKind"`
	RefundValue *float64 `json:"refundValue" bson:"refundValue"`
}

type PricingCancellationPolicy struct {
	Enabled *bool                     `json:"enabled" bson:"enabled"`
	Rules   []PricingCancellationRule `json:"rules" bson:"rules"`
}

type PricingPromoCode struct {
	ID     *string        `json:"id" bson:"id"`
	Code   *string        `json:"code" bson:"code"`
	Action *PricingAction `json:"action" bson:"action"`
}

type PricingAudienceSettings struct {
	Enabled                   *bool              `json:"enabled" bson:"enabled"`
	MemberPrice               *float64           `json:"memberPrice" bson:"memberPrice"`
	VipPrice                  *float64           `json:"vipPrice" bson:"vipPrice"`
	InviteOnlyDiscountPercent *int32             `json:"inviteOnlyDiscountPercent" bson:"inviteOnlyDiscountPercent"`
	PromoCodes                []PricingPromoCode `json:"promoCodes" bson:"promoCodes"`
	SoldOutLabel              *string            `json:"soldOutLabel" bson:"soldOutLabel"`
}

type PricingConfig struct {
	Mode                 *string                    `json:"mode" bson:"mode"`
	BasePrice            *float64                   `json:"basePrice" bson:"basePrice"`
	Currency             *string                    `json:"currency" bson:"currency"`
	TaxMode              *string                    `json:"taxMode" bson:"taxMode"`
	ChargeType           *string                    `json:"chargeType" bson:"chargeType"`
	QuantityRulesEnabled *bool                      `json:"quantityRulesEnabled" bson:"quantityRulesEnabled"`
	QuantityRules        []PricingQuantityRule      `json:"quantityRules" bson:"quantityRules"`
	MinPrice             *float64                   `json:"minPrice" bson:"minPrice"`
	MaxPrice             *float64                   `json:"maxPrice" bson:"maxPrice"`
	Rounding             *string                    `json:"rounding" bson:"rounding"`
	DemandRulesEnabled   *bool                      `json:"demandRulesEnabled" bson:"demandRulesEnabled"`
	DemandRules          []PricingDemandRule        `json:"demandRules" bson:"demandRules"`
	TimeRulesEnabled     *bool                      `json:"timeRulesEnabled" bson:"timeRulesEnabled"`
	TimeRules            []PricingTimeRule          `json:"timeRules" bson:"timeRules"`
	CancellationPolicy   *PricingCancellationPolicy `json:"cancellationPolicy" bson:"cancellationPolicy"`
	SlotPricingEnabled   *bool                      `json:"slotPricingEnabled" bson:"slotPricingEnabled"`
	SlotOverrides        []PricingSlotOverride      `json:"slotOverrides" bson:"slotOverrides"`
	Audience             *PricingAudienceSettings   `json:"audience" bson:"audience"`
	Enabled              *bool                      `json:"enabled" bson:"enabled"`
}

type SubEventGroupItem struct {
	ID          *string `json:"id" bson:"id"`
	Name        *string `json:"name" bson:"name"`
	CapacityMin *int32  `json:"capacityMin" bson:"capacityMin"`
	CapacityMax *int32  `json:"capacityMax" bson:"capacityMax"`
	Source      *string `json:"source" bson:"source"`
}

type SubEventItem struct {
	ID                         *string             `json:"id" bson:"id"`
	Name                       *string             `json:"name" bson:"name"`
	Description                *string             `json:"description" bson:"description"`
	StartAt                    *string             `json:"startAt" bson:"startAt"`
	EndAt                      *string             `json:"endAt" bson:"endAt"`
	Location                   *string             `json:"location" bson:"location"`
	CreatedByUserID            *string             `json:"createdByUserId" bson:"createdByUserId"`
	TournamentGroupCapacityMin *int32              `json:"tournamentGroupCapacityMin" bson:"tournamentGroupCapacityMin"`
	TournamentGroupCapacityMax *int32              `json:"tournamentGroupCapacityMax" bson:"tournamentGroupCapacityMax"`
	TournamentLeaderboardType  *string             `json:"tournamentLeaderboardType" bson:"tournamentLeaderboardType"`
	TournamentAdvancePerGroup  *int32              `json:"tournamentAdvancePerGroup" bson:"tournamentAdvancePerGroup"`
	Optional                   *bool               `json:"optional" bson:"optional"`
	Pricing                    *PricingConfig      `json:"pricing" bson:"pricing"`
	CapacityMin                *int32              `json:"capacityMin" bson:"capacityMin"`
	CapacityMax                *int32              `json:"capacityMax" bson:"capacityMax"`
	MembersAccepted            *int32              `json:"membersAccepted" bson:"membersAccepted"`
	MembersPending             *int32              `json:"membersPending" bson:"membersPending"`
	CarsPending                *int32              `json:"carsPending" bson:"carsPending"`
	AccommodationPending       *int32              `json:"accommodationPending" bson:"accommodationPending"`
	SuppliesPending            *int32              `json:"suppliesPending" bson:"suppliesPending"`
	CarsAccepted               *int32              `json:"carsAccepted" bson:"carsAccepted"`
	AccommodationAccepted      *int32              `json:"accommodationAccepted" bson:"accommodationAccepted"`
	SuppliesAccepted           *int32              `json:"suppliesAccepted" bson:"suppliesAccepted"`
	CarsCapacityMin            *int32              `json:"carsCapacityMin" bson:"carsCapacityMin"`
	CarsCapacityMax            *int32              `json:"carsCapacityMax" bson:"carsCapacityMax"`
	AccommodationCapacityMin   *int32              `json:"accommodationCapacityMin" bson:"accommodationCapacityMin"`
	AccommodationCapacityMax   *int32              `json:"accommodationCapacityMax" bson:"accommodationCapacityMax"`
	SuppliesCapacityMin        *int32              `json:"suppliesCapacityMin" bson:"suppliesCapacityMin"`
	SuppliesCapacityMax        *int32              `json:"suppliesCapacityMax" bson:"suppliesCapacityMax"`
	SlotStartOffsetMinutes     *int32              `json:"slotStartOffsetMinutes" bson:"slotStartOffsetMinutes"`
	SlotDurationMinutes        *int32              `json:"slotDurationMinutes" bson:"slotDurationMinutes"`
	GroupsCount                *int32              `json:"groupsCount" bson:"groupsCount"`
	GroupsPending              *int32              `json:"groupsPending" bson:"groupsPending"`
	StageStatus                *string             `json:"stageStatus" bson:"stageStatus"`
	StageStatusReason          *string             `json:"stageStatusReason" bson:"stageStatusReason"`
	StageStatusUpdatedAt       *string             `json:"stageStatusUpdatedAt" bson:"stageStatusUpdatedAt"`
	StageFinalizedAt           *string             `json:"stageFinalizedAt" bson:"stageFinalizedAt"`
	StageFinalizedByUserID     *string             `json:"stageFinalizedByUserId" bson:"stageFinalizedByUserId"`
	StageResultRevision        *int32              `json:"stageResultRevision" bson:"stageResultRevision"`
	Groups                     []SubEventGroupItem `json:"groups" bson:"groups"`
	RuntimeKind                *string             `json:"runtimeKind" bson:"runtimeKind"`
	EventID                    *string             `json:"eventId" bson:"eventId"`
}

type PolicyItem struct {
	ID          *string `json:"id" bson:"id,omitempty"`
	Title       *string `json:"title" bson:"title,omitempty"`
	Description *string `json:"description" bson:"description,omitempty"`
	Required    *bool   `json:"required" bson:"required,omitempty"`
}

type SubEventDefinition struct {
	ID                         *string        `json:"id" bson:"id"`
	Name                       *string        `json:"name" bson:"name"`
	Description                *string        `json:"description" bson:"description"`
	Timing                     *string        `json:"timing" bson:"timing"`
	OffsetMinutes              *int32         `json:"offsetMinutes" bson:"offsetMinutes"`
	DurationMinutes            *int32         `json:"durationMinutes" bson:"durationMinutes"`
	Location                   *string        `json:"location" bson:"location"`
	TournamentGroupCapacityMin *int32         `json:"tournamentGroupCapacityMin" bson:"tournamentGroupCapacityMin"`
	TournamentGroupCapacityMax *int32         `json:"tournamentGroupCapacityMax" bson:"tournamentGroupCapacityMax"`
	TournamentLeaderboardType  *string        `json:"tournamentLeaderboardType" bson:"tournamentLeaderboardType"`
	TournamentAdvancePerGroup  *int32         `json:"tournamentAdvancePerGroup" bson:"tournamentAdvancePerGroup"`
	Optional                   *bool          `json:"optional" bson:"optional"`
	Pricing                    *PricingConfig `json:"pricing" bson:"pricing"`
	CapacityMin                *int32         `json:"capacityMin" bson:"capacityMin"`
	CapacityMax                *int32         `json:"capacityMax" bson:"capacityMax"`
	Icon                       *string        `json:"icon" bson:"icon"`
}

type EventSlotTemplate struct {
	ID                  *string              `json:"id" bson:"id"`
	StartAt             *string              `json:"startAt" bson:"startAt"`
	OverrideDate        *string              `json:"overrideDate" bson:"overrideDate"`
	Closed              *bool                `json:"closed" bson:"closed"`
	SubEventDefinitions []SubEventDefinition `json:"subEventDefinitions" bson:"subEventDefinitions"`
}

type LocationCoordinates struct {
	Latitude  *float64 `json:"latitude" bson:"latitude"`
	Longitude *float64 `json:"longitude" bson:"longitude"`
}

type TournamentCurrentStage struct {
	ID          *string `json:"id" bson:"id"`
	Name        *string `json:"name" bson:"name"`
	StageNumber *int32  `json:"stageNumber" bson:"stageNumber"`
	TotalStages *int32  `json:"totalStages" bson:"totalStages"`
	Status      *string `json:"status" bson:"status"`
}

type MingleConfiguration struct {
	GroupSize            *int32 `json:"groupSize" bson:"groupSize"`
	PlannedRounds        *int32 `json:"plannedRounds" bson:"plannedRounds"`
	RoundDurationMinutes *int32 `json:"roundDurationMinutes" bson:"roundDurationMinutes"`
	BreakDurationMinutes *int32 `json:"breakDurationMinutes" bson:"breakDurationMinutes"`
	RequireGenderBalance *bool  `json:"requireGenderBalance" bson:"requireGenderBalance"`
}

type EventSlotOccurrence struct {
	ID              *string `json:"id" bson:"id"`
	ParentEventID   *string `json:"parentEventId" bson:"parentEventId"`
	SlotTemplateID  *string `json:"slotTemplateId" bson:"slotTemplateId"`
	Title           *string `json:"title" bson:"title"`
	Timeframe       *string `json:"timeframe" bson:"timeframe"`
	StartAtISO      *string `json:"startAtIso" bson:"startAtIso"`
	EndAtISO        *string `json:"endAtIso" bson:"endAtIso"`
	CapacityTotal   *int32  `json:"capacityTotal" bson:"capacityTotal"`
	AcceptedMembers *int32  `json:"acceptedMembers" bson:"acceptedMembers"`
	PendingMembers  *int32  `json:"pendingMembers" bson:"pendingMembers"`
}

type ActivitySubEventResourceReadRequest struct {
	OwnerID      string `json:"ownerId"`
	SubEventID   string `json:"subEventId"`
	ResourceType string `json:"resourceType"`
}

type ActivitySubEventResourceReadReceipt struct {
	OwnerID      string `json:"ownerId"`
	SubEventID   string `json:"subEventId"`
	GroupID      string `json:"groupId"`
	ResourceType string `json:"resourceType"`
	UserID       string `json:"userId"`
	ReadAtISO    string `json:"readAtIso"`
}

type SubEventSupplyContributionEntry struct {
	ID         string  `json:"id"`
	UserID     string  `json:"userId"`
	Quantity   int     `json:"quantity"`
	AddedAtISO string  `json:"addedAtIso"`
	Name       *string `json:"name"`
	Initials   *string `json:"initials"`
	Gender     *string `json:"gender"`
	Age        *int    `json:"age"`
	City       *string `json:"city"`
}

type SubEventSupplyContributionPage struct {
	Items    []SubEventSupplyContributionEntry `json:"items"`
	Total    int                               `json:"total"`
	Page     int                               `json:"page"`
	PageSize int                               `json:"pageSize"`
}

type AssetRequestBooking struct {
	EventID             *string  `json:"eventId" bson:"eventId"`
	EventTitle          *string  `json:"eventTitle" bson:"eventTitle"`
	SubEventID          *string  `json:"subEventId" bson:"subEventId"`
	SubEventTitle       *string  `json:"subEventTitle" bson:"subEventTitle"`
	SlotKey             *string  `json:"slotKey" bson:"slotKey"`
	SlotLabel           *string  `json:"slotLabel" bson:"slotLabel"`
	Timeframe           *string  `json:"timeframe" bson:"timeframe"`
	StartAtISO          *string  `json:"startAtIso" bson:"startAtIso"`
	EndAtISO            *string  `json:"endAtIso" bson:"endAtIso"`
	Quantity            *int     `json:"quantity" bson:"quantity"`
	TotalAmount         *float64 `json:"totalAmount" bson:"totalAmount"`
	PreviousTotalAmount *float64 `json:"previousTotalAmount" bson:"previousTotalAmount"`
	Currency            *string  `json:"currency" bson:"currency"`
	AcceptedPolicyIDs   []string `json:"acceptedPolicyIds" bson:"acceptedPolicyIds"`
	PaymentSessionID    *string  `json:"paymentSessionId" bson:"paymentSessionId"`
	InventoryApplied    *bool    `json:"inventoryApplied" bson:"inventoryApplied"`
}

type AssetMemberRequest struct {
	ID             *string              `json:"id" bson:"id"`
	UserID         *string              `json:"userId" bson:"userId"`
	Name           string               `json:"name" bson:"name"`
	Initials       string               `json:"initials" bson:"initials"`
	Gender         string               `json:"gender" bson:"gender"`
	Status         string               `json:"status" bson:"status"`
	Note           string               `json:"note" bson:"note"`
	RequestKind    string               `json:"requestKind" bson:"requestKind"`
	RequestedAtISO *string              `json:"requestedAtIso" bson:"requestedAtIso"`
	Booking        *AssetRequestBooking `json:"booking" bson:"booking"`
	MenuActions    []string             `json:"menuActions" bson:"menuActions"`
}

type SubEventResourceMetric struct {
	Accepted    int `json:"accepted" bson:"accepted"`
	Pending     int `json:"pending" bson:"pending"`
	CapacityMin int `json:"capacityMin" bson:"capacityMin"`
	CapacityMax int `json:"capacityMax" bson:"capacityMax"`
}

type SubEventAssignedAssetSettings struct {
	CapacityMin   *int     `json:"capacityMin" bson:"capacityMin"`
	CapacityMax   *int     `json:"capacityMax" bson:"capacityMax"`
	Quantity      *int     `json:"quantity" bson:"quantity"`
	AddedByUserID *string  `json:"addedByUserId" bson:"addedByUserId"`
	RouteEnabled  *bool    `json:"routeEnabled" bson:"routeEnabled"`
	Routes        []string `json:"routes" bson:"routes"`
}

type ActivitySubEventAssetRemovalRequest struct {
	OwnerID          string `json:"ownerId" bson:"ownerId"`
	SubEventID       string `json:"subEventId" bson:"subEventId"`
	AssetOwnerUserID string `json:"assetOwnerUserId" bson:"assetOwnerUserId"`
	AssetID          string `json:"assetId" bson:"assetId"`
	UserID           string `json:"userId" bson:"userId"`
}
