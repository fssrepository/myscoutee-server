package dto

import shared "github.com/fssrepository/myscoutee-server/go/common/dto"

type TicketRevision struct {
	ID       string `json:"id"`
	Revision string `json:"revision"`
}

type TicketSync struct {
	Order      string           `json:"order"`
	Limit      *int             `json:"limit"`
	KnownItems []TicketRevision `json:"knownItems"`
	LoadedTail TicketRevision   `json:"loadedTail"`
}

type TicketValidation struct {
	Code string `json:"code"`
}

type AssetRequestMetrics struct {
	AllItems      int `json:"allItems" bson:"allItems"`
	ActiveItems   int `json:"activeItems" bson:"activeItems"`
	AssignedItems int `json:"assignedItems" bson:"assignedItems"`
	BorrowedItems int `json:"borrowedItems" bson:"borrowedItems"`
	PendingItems  int `json:"pendingItems" bson:"pendingItems"`
}

type AssetBorrowWindow struct {
	EventID    *string `json:"eventId" bson:"eventId"`
	SubEventID *string `json:"subEventId" bson:"subEventId"`
	StartAtISO *string `json:"startAtIso" bson:"startAtIso"`
	EndAtISO   *string `json:"endAtIso" bson:"endAtIso"`
}

type AssetDetail struct {
	ID                 string                      `json:"id" bson:"id"`
	Type               *string                     `json:"type" bson:"type"`
	Title              string                      `json:"title" bson:"title"`
	Subtitle           string                      `json:"subtitle" bson:"subtitle"`
	Category           string                      `json:"category" bson:"category"`
	City               string                      `json:"city" bson:"city"`
	CapacityTotal      int                         `json:"capacityTotal" bson:"capacityTotal"`
	Quantity           int                         `json:"quantity" bson:"quantity"`
	Details            string                      `json:"details" bson:"details"`
	ImageURL           string                      `json:"imageUrl" bson:"imageUrl"`
	SourceLink         string                      `json:"sourceLink" bson:"sourceLink"`
	Routes             []string                    `json:"routes" bson:"routes"`
	PoliciesEnabled    bool                        `json:"policiesEnabled" bson:"policiesEnabled"`
	Policies           []shared.PolicyItem         `json:"policies" bson:"policies"`
	Pricing            *shared.PricingConfig       `json:"pricing" bson:"pricing"`
	Visibility         string                      `json:"visibility" bson:"visibility"`
	Status             string                      `json:"status" bson:"status"`
	OwnerUserID        *string                     `json:"ownerUserId" bson:"ownerUserId"`
	OwnerName          *string                     `json:"ownerName" bson:"ownerName"`
	Requests           []shared.AssetMemberRequest `json:"requests" bson:"requests"`
	Metrics            AssetRequestMetrics         `json:"metrics" bson:"metrics"`
	MenuActions        []string                    `json:"menuActions" bson:"menuActions"`
	OwnerReleasedAtISO string                      `json:"ownerReleasedAtIso" bson:"ownerReleasedAtIso"`
	BorrowWindow       *AssetBorrowWindow          `json:"borrowWindow" bson:"borrowWindow"`
	OwnerAvatarURL     *string                     `json:"ownerAvatarUrl" bson:"ownerAvatarUrl"`
	ModerationStatus   *string                     `json:"moderationStatus" bson:"moderationStatus"`
}

type Asset struct {
	ID                 string                      `json:"id" bson:"id"`
	Type               *string                     `json:"type" bson:"type"`
	Title              string                      `json:"title" bson:"title"`
	Subtitle           string                      `json:"subtitle" bson:"subtitle"`
	Category           string                      `json:"category" bson:"category"`
	City               string                      `json:"city" bson:"city"`
	CapacityTotal      int                         `json:"capacityTotal" bson:"capacityTotal"`
	Quantity           int                         `json:"quantity" bson:"quantity"`
	Description        string                      `json:"description" bson:"description"`
	ImageURL           string                      `json:"imageUrl" bson:"imageUrl"`
	SourceLink         string                      `json:"sourceLink" bson:"sourceLink"`
	LocationLabel      string                      `json:"locationLabel" bson:"locationLabel"`
	PriceLabel         *string                     `json:"priceLabel" bson:"priceLabel"`
	PoliciesEnabled    bool                        `json:"policiesEnabled" bson:"policiesEnabled"`
	PolicyCount        int                         `json:"policyCount" bson:"policyCount"`
	Visibility         string                      `json:"visibility" bson:"visibility"`
	Status             string                      `json:"status" bson:"status"`
	OwnerUserID        *string                     `json:"ownerUserId" bson:"ownerUserId"`
	OwnerName          *string                     `json:"ownerName" bson:"ownerName"`
	Requests           []shared.AssetMemberRequest `json:"requests" bson:"requests"`
	Metrics            AssetRequestMetrics         `json:"metrics" bson:"metrics"`
	MenuActions        []string                    `json:"menuActions" bson:"menuActions"`
	OwnerReleasedAtISO string                      `json:"ownerReleasedAtIso" bson:"ownerReleasedAtIso"`
	OwnerAvatarURL     *string                     `json:"ownerAvatarUrl" bson:"ownerAvatarUrl"`
	ModerationStatus   *string                     `json:"moderationStatus" bson:"moderationStatus"`
}
type AssetExploreQuery struct {
	Type, Category, StartAtISO, EndAtISO, Cursor, Order string
	Page, PageSize                                      *int
}

type AssetExplorePage struct {
	Items                []Asset           `json:"items"`
	Total                int               `json:"total"`
	NextCursor           *string           `json:"nextCursor"`
	CheckoutResultStates map[string]string `json:"checkoutResultStates"`
}

type AssetAvailabilityQuery struct {
	DateISO, RangeStart, RangeEnd, Filter, Order, Cursor string
	Page, PageSize                                       *int
}

type AssetOccupancyStat struct {
	ID              string `json:"id"`
	AssetID         string `json:"assetId"`
	OwnerUserID     string `json:"ownerUserId"`
	DateISO         string `json:"dateIso"`
	StartAtISO      string `json:"startAtIso"`
	EndAtISO        string `json:"endAtIso"`
	Occupied        int    `json:"occupied"`
	Capacity        int    `json:"capacity"`
	PendingCount    int    `json:"pendingCount"`
	PendingQuantity int    `json:"pendingQuantity"`
	ItemCount       int    `json:"itemCount"`
}

type AssetOccupancyRow struct {
	ID                 string   `json:"id"`
	AssetID            string   `json:"assetId"`
	OwnerUserID        string   `json:"ownerUserId"`
	UserID             string   `json:"userId"`
	DateISO            string   `json:"dateIso"`
	StartAtISO         *string  `json:"startAtIso"`
	EndAtISO           *string  `json:"endAtIso"`
	Title              string   `json:"title"`
	Subtitle           *string  `json:"subtitle"`
	Detail             *string  `json:"detail"`
	ScheduleLabel      *string  `json:"scheduleLabel"`
	AvatarInitials     *string  `json:"avatarInitials"`
	AvatarURL          *string  `json:"avatarUrl"`
	Gender             string   `json:"gender"`
	Status             string   `json:"status"`
	RequestKind        string   `json:"requestKind"`
	Quantity           int      `json:"quantity"`
	Occupied           int      `json:"occupied"`
	Capacity           int      `json:"capacity"`
	Remaining          int      `json:"remaining"`
	PendingCount       int      `json:"pendingCount"`
	PendingQuantity    int      `json:"pendingQuantity"`
	EventID            *string  `json:"eventId"`
	EventTitle         *string  `json:"eventTitle"`
	SubEventID         *string  `json:"subEventId"`
	SubEventTitle      *string  `json:"subEventTitle"`
	SubEventStartAtISO *string  `json:"subEventStartAtIso"`
	SubEventEndAtISO   *string  `json:"subEventEndAtIso"`
	MenuActions        []string `json:"menuActions"`
	WorkspaceGroupID   *string  `json:"workspaceGroupId"`
	WorkspaceGroupName *string  `json:"workspaceGroupName"`
}

type AssetOccupancyPage[T any] struct {
	Items      []T     `json:"items"`
	Total      int     `json:"total"`
	NextCursor *string `json:"nextCursor"`
}

type AssetMakeManagerRequest struct {
	UserID       string `json:"userId"`
	AssetID      string `json:"assetId"`
	TargetUserID string `json:"targetUserId"`
}

type AssetDeleteRequest struct {
	UserID  string `json:"userId"`
	AssetID string `json:"assetId"`
}

type AssetWrite struct {
	ID              string                       `json:"id" bson:"id"`
	Type            string                       `json:"type" bson:"type"`
	Title           string                       `json:"title" bson:"title"`
	Subtitle        string                       `json:"subtitle" bson:"subtitle"`
	Category        string                       `json:"category" bson:"category"`
	City            string                       `json:"city" bson:"city"`
	CapacityTotal   int32                        `json:"capacityTotal" bson:"capacityTotal"`
	Quantity        *int32                       `json:"quantity" bson:"quantity"`
	Description     string                       `json:"description" bson:"description"`
	Details         string                       `json:"details" bson:"details"`
	ImageURL        string                       `json:"imageUrl" bson:"imageUrl"`
	SourceLink      string                       `json:"sourceLink" bson:"sourceLink"`
	Routes          []string                     `json:"routes" bson:"routes"`
	PoliciesEnabled bool                         `json:"policiesEnabled" bson:"policiesEnabled"`
	Policies        []*shared.PolicyItem         `json:"policies" bson:"policies"`
	Pricing         *shared.PricingConfig        `json:"pricing" bson:"pricing"`
	Visibility      string                       `json:"visibility" bson:"visibility"`
	Requests        []*shared.AssetMemberRequest `json:"requests" bson:"requests"`
}

type AssetReplaceRequest struct {
	UserID string        `json:"userId" bson:"userId"`
	Assets []*AssetWrite `json:"assets" bson:"assets"`
}

type AssetUpsertRequest struct {
	UserID string      `json:"userId" bson:"userId"`
	Asset  *AssetWrite `json:"asset" bson:"asset"`
}

type AssetRequestsSaveRequest struct {
	UserID   string                       `json:"userId" bson:"userId"`
	AssetID  string                       `json:"assetId" bson:"assetId"`
	Requests []*shared.AssetMemberRequest `json:"requests" bson:"requests"`
}

type AssetMemberStatusChangeRequest struct {
	AssetID               string                     `json:"assetId" bson:"assetId"`
	EventID               string                     `json:"eventId" bson:"eventId"`
	SubEventID            string                     `json:"subEventId" bson:"subEventId"`
	ActorUserID           string                     `json:"actorUserId" bson:"actorUserId"`
	Action                string                     `json:"action" bson:"action"`
	Request               *shared.AssetMemberRequest `json:"request" bson:"request"`
	PaymentSessionID      string                     `json:"paymentSessionId" bson:"paymentSessionId"`
	PreviousManagerUserID string                     `json:"previousManagerUserId" bson:"previousManagerUserId"`
	AcceptedPolicyIDs     []string                   `json:"acceptedPolicyIds" bson:"acceptedPolicyIds"`
}

type AssetMemberStatusChange struct {
	AssetID                   string         `json:"assetId"`
	EventID                   string         `json:"eventId"`
	SubEventID                string         `json:"subEventId"`
	UserID                    string         `json:"userId"`
	PreviousStatus            *string        `json:"previousStatus"`
	Status                    string         `json:"status"`
	AcceptedMemberDelta       int            `json:"acceptedMemberDelta"`
	PendingMemberDelta        int            `json:"pendingMemberDelta"`
	ResourceAssignmentRemoved bool           `json:"resourceAssignmentRemoved"`
	PaymentTotals             map[string]any `json:"paymentTotals"`
}
