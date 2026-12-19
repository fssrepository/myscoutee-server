package dto

import (
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/dto"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
)

type PricingSummaryRow struct {
	Key        string   `json:"key" bson:"key"`
	Label      string   `json:"label" bson:"label"`
	Detail     *string  `json:"detail" bson:"detail"`
	Amount     *float64 `json:"amount" bson:"amount"`
	Currency   string   `json:"currency" bson:"currency"`
	Multiplier int32    `json:"multiplier" bson:"multiplier"`
}

type CheckoutSlot struct {
	ID                 string              `json:"id"`
	ParentEventID      string              `json:"parentEventId"`
	SlotSourceID       string              `json:"slotSourceId"`
	SlotTemplateID     string              `json:"slotTemplateId"`
	Title              *string             `json:"title"`
	Timeframe          string              `json:"timeframe"`
	StartAtISO         string              `json:"startAtIso"`
	EndAtISO           string              `json:"endAtIso"`
	CapacityTotal      int                 `json:"capacityTotal"`
	AcceptedMembers    int                 `json:"acceptedMembers"`
	PendingMembers     int                 `json:"pendingMembers"`
	AvailableSlots     int                 `json:"availableSlots"`
	BookedByViewer     bool                `json:"bookedByViewer"`
	Amount             float64             `json:"amount"`
	Currency           string              `json:"currency"`
	PricingSummaryRows []PricingSummaryRow `json:"pricingSummaryRows"`
}

type CheckoutSlotDay struct {
	DateKey        string  `json:"dateKey"`
	SlotCount      int     `json:"slotCount"`
	AvailableSlots int     `json:"availableSlots"`
	BookedByViewer bool    `json:"bookedByViewer"`
	LowestAmount   float64 `json:"lowestAmount"`
	Currency       *string `json:"currency"`
}

type CheckoutLineItem struct {
	ID       string  `json:"id" bson:"id"`
	Kind     string  `json:"kind" bson:"kind"`
	Label    string  `json:"label" bson:"label"`
	Detail   string  `json:"detail" bson:"detail"`
	Amount   float64 `json:"amount" bson:"amount"`
	Currency string  `json:"currency" bson:"currency"`
}

type CheckoutBasketItem struct {
	ID                 string              `json:"id" bson:"id"`
	Kind               string              `json:"kind" bson:"kind"`
	SourceID           string              `json:"sourceId" bson:"sourceId"`
	SlotSourceID       string              `json:"slotSourceId" bson:"slotSourceId"`
	SlotTemplateID     string              `json:"slotTemplateId" bson:"slotTemplateId"`
	SelectedDateKey    string              `json:"selectedDateKey" bson:"selectedDateKey"`
	SubEventID         string              `json:"subEventId" bson:"subEventId"`
	ResourceType       string              `json:"resourceType" bson:"resourceType"`
	Label              string              `json:"label" bson:"label"`
	Detail             string              `json:"detail" bson:"detail"`
	Amount             float64             `json:"amount" bson:"amount"`
	Currency           string              `json:"currency" bson:"currency"`
	Quantity           int                 `json:"quantity" bson:"quantity"`
	Status             string              `json:"status" bson:"status"`
	ResultState        string              `json:"resultState" bson:"resultState"`
	PricingSummaryRows []PricingSummaryRow `json:"pricingSummaryRows" bson:"pricingSummaryRows"`
	CheckoutSessionID  string              `json:"checkoutSessionId" bson:"checkoutSessionId"`
	CreatedAtISO       string              `json:"createdAtIso" bson:"createdAtIso"`
	UpdatedAtISO       string              `json:"updatedAtIso" bson:"updatedAtIso"`
	ExpiresAtISO       string              `json:"expiresAtIso" bson:"expiresAtIso"`
}

type CheckoutBasket struct {
	UserID             string               `json:"userId"`
	SourceID           string               `json:"sourceId"`
	Status             string               `json:"status"`
	Items              []CheckoutBasketItem `json:"items"`
	PricingSummaryRows []PricingSummaryRow  `json:"pricingSummaryRows"`
	LineItems          []CheckoutLineItem   `json:"lineItems"`
	TotalAmount        float64              `json:"totalAmount"`
	Currency           string               `json:"currency"`
	SlotSourceID       *string              `json:"slotSourceId"`
	SelectedDateKey    *string              `json:"selectedDateKey"`
	CheckoutSessionID  *string              `json:"checkoutSessionId"`
	ExpiresAtISO       *string              `json:"expiresAtIso"`
	AppliedPromoCodes  []string             `json:"appliedPromoCodes"`
}

type CheckoutStateChange struct {
	SourceID          string `json:"sourceId"`
	CheckoutState     string `json:"checkoutState"`
	ResultState       string `json:"resultState"`
	CheckoutSessionID string `json:"checkoutSessionId"`
}

type CheckoutAssetSelection struct {
	SubEventID   string `json:"subEventId"`
	ResourceType string `json:"resourceType"`
}
type CheckoutRequest struct {
	UserID              string                   `json:"userId"`
	OptionalSubEventIDs []string                 `json:"optionalSubEventIds"`
	AssetSelections     []CheckoutAssetSelection `json:"assetSelections"`
	AcceptedPolicyIDs   []string                 `json:"acceptedPolicyIds"`
	PricingSummaryRows  []PricingSummaryRow      `json:"pricingSummaryRows"`
	LineItems           []CheckoutLineItem       `json:"lineItems"`
	TotalAmount         float64                  `json:"totalAmount"`
	PendingReason       string                   `json:"pendingReason"`
	PaymentMethodID     string                   `json:"paymentMethodId"`

	SourceID          string                `json:"sourceId"`
	SlotSourceID      string                `json:"slotSourceId"`
	CheckoutState     string                `json:"checkoutState"`
	Currency          string                `json:"currency"`
	AppliedPromoCodes []string              `json:"appliedPromoCodes"`
	BasketItems       []*CheckoutBasketItem `json:"basketItems"`
}

type CheckoutSlotsQuery struct {
	EventID    string `json:"eventId"`
	View       string `json:"view"`
	Order      string `json:"order"`
	AnchorDate string `json:"anchorDate"`
	RangeStart string `json:"rangeStart"`
	RangeEnd   string `json:"rangeEnd"`
	Limit      *int   `json:"limit"`
	Cursor     string `json:"cursor"`
}

type CheckoutOptionalSubEvent struct {
	ID                 string              `json:"id"`
	Name               string              `json:"name"`
	Description        *string             `json:"description"`
	StartAt            *string             `json:"startAt"`
	EndAt              *string             `json:"endAt"`
	CapacityTotal      int                 `json:"capacityTotal"`
	ReservedCount      int                 `json:"reservedCount"`
	AvailableCount     int                 `json:"availableCount"`
	Amount             float64             `json:"amount"`
	Currency           string              `json:"currency"`
	PricingSummaryRows []PricingSummaryRow `json:"pricingSummaryRows"`
}

type CheckoutSlotsResult struct {
	EventID           string                     `json:"eventId"`
	Mode              *string                    `json:"mode"`
	Days              []CheckoutSlotDay          `json:"days"`
	Slots             []CheckoutSlot             `json:"slots"`
	Total             int                        `json:"total"`
	NextCursor        *string                    `json:"nextCursor"`
	Currency          string                     `json:"currency"`
	OptionalSubEvents []CheckoutOptionalSubEvent `json:"optionalSubEvents"`
	CheckoutBasket    *CheckoutBasket            `json:"checkoutBasket"`
}
type CheckoutReservations struct {
	Slots, Optional map[string]int
}

type CheckoutSession struct {
	ID         string  `json:"id"`
	Provider   string  `json:"provider"`
	Mode       string  `json:"mode"`
	Status     string  `json:"status"`
	Amount     float64 `json:"amount"`
	Currency   string  `json:"currency"`
	PaymentURL *string `json:"paymentUrl"`
}

type EventDetail struct {
	SyncKey                     string                           `json:"syncKey"`
	ID                          string                           `json:"id"`
	UserID                      string                           `json:"userId"`
	Type                        string                           `json:"type"`
	Status                      string                           `json:"status"`
	StatusBeforeSuppression     string                           `json:"statusBeforeSuppression"`
	AdminIDs                    []string                         `json:"adminIds"`
	Avatar                      string                           `json:"avatar"`
	Title                       string                           `json:"title"`
	Subtitle                    string                           `json:"subtitle"`
	Timeframe                   string                           `json:"timeframe"`
	Inviter                     *string                          `json:"inviter"`
	Unread                      int                              `json:"unread"`
	Activity                    int                              `json:"activity"`
	TrashedAtISO                *string                          `json:"trashedAtIso"`
	CreatorUserID               string                           `json:"creatorUserId"`
	CreatorName                 string                           `json:"creatorName"`
	CreatorInitials             string                           `json:"creatorInitials"`
	CreatorGender               string                           `json:"creatorGender"`
	CreatorCity                 string                           `json:"creatorCity"`
	Visibility                  string                           `json:"visibility"`
	BlindMode                   string                           `json:"blindMode"`
	StartAtISO                  string                           `json:"startAtIso"`
	EndAtISO                    string                           `json:"endAtIso"`
	DistanceKm                  *float64                         `json:"distanceKm"`
	ImageURL                    string                           `json:"imageUrl"`
	SourceLink                  string                           `json:"sourceLink"`
	Location                    string                           `json:"location"`
	LocationCoordinates         *shared.LocationCoordinates      `json:"locationCoordinates"`
	CapacityMin                 *int                             `json:"capacityMin"`
	CapacityMax                 *int                             `json:"capacityMax"`
	CapacityTotal               int                              `json:"capacityTotal"`
	CapacityTotalActual         int                              `json:"capacityTotalActual"`
	Full                        bool                             `json:"full"`
	AutoInviter                 bool                             `json:"autoInviter"`
	Frequency                   string                           `json:"frequency"`
	Ticketing                   bool                             `json:"ticketing"`
	ApprovalRequired            bool                             `json:"approvalRequired"`
	Pricing                     *shared.PricingConfig            `json:"pricing"`
	PoliciesEnabled             bool                             `json:"policiesEnabled"`
	Policies                    []shared.PolicyItem              `json:"policies"`
	SlotsEnabled                bool                             `json:"slotsEnabled"`
	SlotTemplates               []shared.EventSlotTemplate       `json:"slotTemplates"`
	ParentEventID               string                           `json:"parentEventId"`
	SlotTemplateID              string                           `json:"slotTemplateId"`
	Generated                   bool                             `json:"generated"`
	EventType                   string                           `json:"eventType"`
	NextSlot                    *shared.EventSlotOccurrence      `json:"nextSlot"`
	UpcomingSlots               []shared.EventSlotOccurrence     `json:"upcomingSlots"`
	AcceptedMembers             int                              `json:"acceptedMembers"`
	PendingMembers              int                              `json:"pendingMembers"`
	AcceptedMemberUserIDs       []string                         `json:"acceptedMemberUserIds"`
	PendingMemberUserIDs        []string                         `json:"pendingMemberUserIds"`
	InvitedMemberUserIDs        []string                         `json:"invitedMemberUserIds"`
	PendingRequestMemberUserIDs []string                         `json:"pendingRequestMemberUserIds"`
	PendingReason               *string                          `json:"pendingReason"`
	Topics                      []string                         `json:"topics"`
	SubEventsEnabled            bool                             `json:"subEventsEnabled"`
	SubEventDefinitions         []shared.SubEventDefinition      `json:"subEventDefinitions"`
	SubEvents                   []shared.SubEventItem            `json:"subEvents"`
	Mode                        string                           `json:"mode"`
	MingleConfiguration         *shared.MingleConfiguration      `json:"mingleConfiguration"`
	CurrentStage                *shared.TournamentCurrentStage   `json:"currentStage"`
	Rating                      float64                          `json:"rating"`
	Boost                       float64                          `json:"boost"`
	Affinity                    float64                          `json:"affinity"`
	PaymentSessionID            *string                          `json:"paymentSessionId"`
	ImageURLs                   []string                         `json:"imageUrls"`
	ImageDetails                map[string]media.ImageDetailsDTO `json:"imageDetails"`
	PaymentDeadlineHours        int                              `json:"paymentDeadlineHours"`
	PaymentDeadlineEnabled      bool                             `json:"paymentDeadlineEnabled"`
	CampaignID                  *string                          `json:"campaignId"`
}

type EventSubEventsQuery struct {
	UserID            string `json:"userId"`
	EventID           string `json:"eventId"`
	Order             string `json:"order"`
	View              string `json:"view"`
	AnchorDate        string `json:"anchorDate"`
	RangeStart        string `json:"rangeStart"`
	RangeEnd          string `json:"rangeEnd"`
	ParticipantOnly   bool   `json:"participantOnly"`
	Page              int32  `json:"page"`
	PageSize          *int32 `json:"pageSize"`
	Cursor            string `json:"cursor"`
	CalendarCellLimit *int32 `json:"calendarCellLimit"`
	CalendarTimeZone  string `json:"calendarTimeZone"`
}
type EventSubEventsSlot struct {
	ID             string                         `json:"id"`
	ParentEventID  string                         `json:"parentEventId"`
	SlotSourceID   *string                        `json:"slotSourceId"`
	SlotTemplateID *string                        `json:"slotTemplateId"`
	Title          *string                        `json:"title"`
	Timeframe      *string                        `json:"timeframe"`
	StartAt        string                         `json:"startAt"`
	EndAt          string                         `json:"endAt"`
	SubEventItems  []shared.SubEventItem          `json:"subEventItems"`
	CurrentStage   *shared.TournamentCurrentStage `json:"currentStage"`
}
type EventSubEventsCalendarCell struct {
	StartAt string `json:"startAt"`
	EndAt   string `json:"endAt"`
	Count   int    `json:"count"`
}
type EventSubEventsResult struct {
	Mode               string                       `json:"mode"`
	Slots              []EventSubEventsSlot         `json:"slots"`
	Total              int                          `json:"total"`
	NextCursor         *string                      `json:"nextCursor"`
	CanAccessResources bool                         `json:"canAccessResources"`
	CalendarCells      []EventSubEventsCalendarCell `json:"calendarCells"`
}

type EventStageActionRequest struct {
	UserID        string `json:"userId"`
	SourceID      string `json:"sourceId"`
	SlotSourceID  string `json:"slotSourceId"`
	SubEventID    string `json:"subEventId"`
	SubEventIndex *int   `json:"subEventIndex"`
	Action        string `json:"action"`
	Reason        string `json:"reason"`
}

type EventsFilterRequest struct {
	UserID                   *string `json:"userId" bson:"userId"`
	Filter                   *string `json:"filter" bson:"filter"`
	HostingPublicationFilter *string `json:"hostingPublicationFilter" bson:"hostingPublicationFilter"`
	SecondaryFilter          *string `json:"secondaryFilter" bson:"secondaryFilter"`
	Sort                     *string `json:"sort" bson:"sort"`
	View                     *string `json:"view" bson:"view"`
	Limit                    *int32  `json:"limit" bson:"limit"`
	Cursor                   *string `json:"cursor" bson:"cursor"`
	AnchorDate               *string `json:"anchorDate" bson:"anchorDate"`
	RangeStart               *string `json:"rangeStart" bson:"rangeStart"`
	RangeEnd                 *string `json:"rangeEnd" bson:"rangeEnd"`
	CampaignID               *string `json:"campaignId" bson:"campaignId"`
}

type EventsExploreQuery struct {
	UserID            *string   `json:"userId" bson:"userId"`
	Order             *string   `json:"order" bson:"order"`
	View              *string   `json:"view" bson:"view"`
	FriendsOnly       *bool     `json:"friendsOnly" bson:"friendsOnly"`
	OpenSpotsOnly     *bool     `json:"openSpotsOnly" bson:"openSpotsOnly"`
	Topic             *string   `json:"topic" bson:"topic"`
	Limit             *int32    `json:"limit" bson:"limit"`
	Cursor            *string   `json:"cursor" bson:"cursor"`
	ExcludedSourceIDs *[]string `json:"excludedSourceIds" bson:"excludedSourceIds"`
	Mode              *string   `json:"mode" bson:"mode"`
	FollowedOnly      *bool     `json:"followedOnly" bson:"followedOnly"`
}

type Event struct {
	ID                          *string                        `json:"id"`
	UserID                      *string                        `json:"userId"`
	Status                      string                         `json:"status"`
	AdminIDs                    []string                       `json:"adminIds"`
	Title                       string                         `json:"title"`
	Subtitle                    string                         `json:"subtitle"`
	Timeframe                   string                         `json:"timeframe"`
	Inviter                     *string                        `json:"inviter"`
	Activity                    int                            `json:"activity"`
	CreatorUserID               *string                        `json:"creatorUserId"`
	CreatorName                 string                         `json:"creatorName"`
	CreatorInitials             string                         `json:"creatorInitials"`
	CreatorAvatarURL            string                         `json:"creatorAvatarUrl"`
	CreatorCity                 string                         `json:"creatorCity"`
	OrganizerUserID             *string                        `json:"organizerUserId"`
	Visibility                  string                         `json:"visibility"`
	StartAtISO                  *string                        `json:"startAtIso"`
	EndAtISO                    *string                        `json:"endAtIso"`
	DistanceKm                  float64                        `json:"distanceKm"`
	ImageURL                    string                         `json:"imageUrl"`
	Location                    string                         `json:"location"`
	CapacityMin                 *int                           `json:"capacityMin"`
	CapacityMax                 *int                           `json:"capacityMax"`
	CapacityTotal               int                            `json:"capacityTotal"`
	Full                        bool                           `json:"full"`
	EventType                   string                         `json:"eventType"`
	Mode                        string                         `json:"mode"`
	CurrentStage                *shared.TournamentCurrentStage `json:"currentStage"`
	Ticketing                   bool                           `json:"ticketing"`
	Pricing                     *shared.PricingConfig          `json:"pricing"`
	PoliciesEnabled             bool                           `json:"policiesEnabled"`
	Policies                    []shared.PolicyItem            `json:"policies"`
	SlotsEnabled                bool                           `json:"slotsEnabled"`
	SlotTemplates               []shared.EventSlotTemplate     `json:"slotTemplates"`
	NextSlot                    *shared.EventSlotOccurrence    `json:"nextSlot"`
	UpcomingSlots               []shared.EventSlotOccurrence   `json:"upcomingSlots"`
	SubEventsEnabled            bool                           `json:"subEventsEnabled"`
	SubEventDefinitions         []shared.SubEventDefinition    `json:"subEventDefinitions"`
	SubEvents                   []shared.SubEventItem          `json:"subEvents"`
	AcceptedMembers             int                            `json:"acceptedMembers"`
	PendingMembers              int                            `json:"pendingMembers"`
	AcceptedMemberUserIDs       []string                       `json:"acceptedMemberUserIds"`
	PendingMemberUserIDs        []string                       `json:"pendingMemberUserIds"`
	InvitedMemberUserIDs        []string                       `json:"invitedMemberUserIds"`
	PendingRequestMemberUserIDs []string                       `json:"pendingRequestMemberUserIds"`
	PendingReason               *string                        `json:"pendingReason"`
	CurrentUserMembershipStatus string                         `json:"currentUserMembershipStatus"`
	ApprovalRequired            bool                           `json:"approvalRequired"`
	CheckoutResultState         *string                        `json:"checkoutResultState"`
	Boost                       float64                        `json:"boost"`
	Watched                     bool                           `json:"watched"`
	SourceLink                  string                         `json:"sourceLink"`
	ModerationStatus            *string                        `json:"moderationStatus"`
	PaymentDeadlineHours        int                            `json:"paymentDeadlineHours"`
	PaymentDeadlineEnabled      bool                           `json:"paymentDeadlineEnabled"`
	Cancelled                   bool                           `json:"cancelled"`
	CancellationRefundsPending  bool                           `json:"cancellationRefundsPending"`
	CanCancelForFullRefund      bool                           `json:"canCancelForFullRefund"`
	CampaignID                  *string                        `json:"campaignId"`
}

type EventSyncRequest struct {
	SyncKey                *string                          `json:"syncKey" bson:"syncKey"`
	ID                     *string                          `json:"id" bson:"id"`
	UserID                 *string                          `json:"userId" bson:"userId"`
	Status                 *string                          `json:"status" bson:"status"`
	Title                  *string                          `json:"title" bson:"title"`
	Subtitle               *string                          `json:"subtitle" bson:"subtitle"`
	Timeframe              *string                          `json:"timeframe" bson:"timeframe"`
	Activity               *int32                           `json:"activity" bson:"activity"`
	CreatorUserID          *string                          `json:"creatorUserId" bson:"creatorUserId"`
	CreatorName            *string                          `json:"creatorName" bson:"creatorName"`
	CreatorInitials        *string                          `json:"creatorInitials" bson:"creatorInitials"`
	CreatorGender          *string                          `json:"creatorGender" bson:"creatorGender"`
	CreatorCity            *string                          `json:"creatorCity" bson:"creatorCity"`
	Visibility             *string                          `json:"visibility" bson:"visibility"`
	BlindMode              *string                          `json:"blindMode" bson:"blindMode"`
	StartAtISO             *string                          `json:"startAtIso" bson:"startAtIso"`
	EndAtISO               *string                          `json:"endAtIso" bson:"endAtIso"`
	ImageURL               *string                          `json:"imageUrl" bson:"imageUrl"`
	SourceLink             *string                          `json:"sourceLink" bson:"sourceLink"`
	Location               *string                          `json:"location" bson:"location"`
	LocationCoordinates    *shared.LocationCoordinates      `json:"locationCoordinates" bson:"locationCoordinates"`
	CapacityMin            *int32                           `json:"capacityMin" bson:"capacityMin"`
	CapacityMax            *int32                           `json:"capacityMax" bson:"capacityMax"`
	CapacityTotal          *int32                           `json:"capacityTotal" bson:"capacityTotal"`
	AutoInviter            *bool                            `json:"autoInviter" bson:"autoInviter"`
	Frequency              *string                          `json:"frequency" bson:"frequency"`
	Ticketing              *bool                            `json:"ticketing" bson:"ticketing"`
	ApprovalRequired       *bool                            `json:"approvalRequired" bson:"approvalRequired"`
	Pricing                *shared.PricingConfig            `json:"pricing" bson:"pricing"`
	PoliciesEnabled        *bool                            `json:"policiesEnabled" bson:"policiesEnabled"`
	Policies               *[]shared.PolicyItem             `json:"policies" bson:"policies"`
	SlotsEnabled           *bool                            `json:"slotsEnabled" bson:"slotsEnabled"`
	SlotTemplates          *[]shared.EventSlotTemplate      `json:"slotTemplates" bson:"slotTemplates"`
	ParentEventID          *string                          `json:"parentEventId" bson:"parentEventId"`
	SlotTemplateID         *string                          `json:"slotTemplateId" bson:"slotTemplateId"`
	Generated              *bool                            `json:"generated" bson:"generated"`
	EventType              *string                          `json:"eventType" bson:"eventType"`
	NextSlot               *shared.EventSlotOccurrence      `json:"nextSlot" bson:"nextSlot"`
	Topics                 *[]string                        `json:"topics" bson:"topics"`
	SubEventsEnabled       *bool                            `json:"subEventsEnabled" bson:"subEventsEnabled"`
	SubEventDefinitions    *[]shared.SubEventDefinition     `json:"subEventDefinitions" bson:"subEventDefinitions"`
	Mode                   *string                          `json:"mode" bson:"mode"`
	MingleConfiguration    *shared.MingleConfiguration      `json:"mingleConfiguration" bson:"mingleConfiguration"`
	PaymentSessionID       *string                          `json:"paymentSessionId" bson:"paymentSessionId"`
	ImageURLs              *[]string                        `json:"imageUrls" bson:"imageUrls"`
	ImageDetails           map[string]media.ImageDetailsDTO `json:"imageDetails" bson:"imageDetails"`
	PaymentDeadlineHours   *int32                           `json:"paymentDeadlineHours" bson:"paymentDeadlineHours"`
	PaymentDeadlineEnabled *bool                            `json:"paymentDeadlineEnabled" bson:"paymentDeadlineEnabled"`
	CampaignID             *string                          `json:"campaignId" bson:"campaignId"`
}
