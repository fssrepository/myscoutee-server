package dto

import shared "github.com/fssrepository/myscoutee-server/go/common/dto"

type ServiceOffering struct {
	ID              *string                    `json:"id" bson:"_id,omitempty"`
	BaseGroupID     string                     `json:"baseGroupId" bson:"baseGroupId"`
	OwnerAccountID  string                     `json:"ownerAccountId" bson:"ownerAccountId"`
	Title           *string                    `json:"title" bson:"title"`
	Description     *string                    `json:"description" bson:"description"`
	Category        string                     `json:"category" bson:"category"`
	ImageURLs       []string                   `json:"imageUrls" bson:"imageUrls"`
	MaxDistanceKm   *float64                   `json:"maxDistanceKm" bson:"maxDistanceKm"`
	Languages       []string                   `json:"languages" bson:"languages"`
	StaffAccountIDs []string                   `json:"staffAccountIds" bson:"staffAccountIds"`
	SlotsEnabled    bool                       `json:"slotsEnabled" bson:"slotsEnabled"`
	StartAtISO      *string                    `json:"startAtIso" bson:"startAtIso"`
	EndAtISO        *string                    `json:"endAtIso" bson:"endAtIso"`
	Frequency       string                     `json:"frequency" bson:"frequency"`
	DurationMinutes int32                      `json:"durationMinutes" bson:"durationMinutes"`
	SlotTemplates   []shared.EventSlotTemplate `json:"slotTemplates" bson:"slotTemplates"`
	Pricing         *shared.PricingConfig      `json:"pricing" bson:"pricing"`
	Status          string                     `json:"status" bson:"status"`
	CreatedAtISO    string                     `json:"createdAtIso" bson:"createdAtIso"`
	UpdatedAtISO    string                     `json:"updatedAtIso" bson:"updatedAtIso"`
	Version         *int64                     `json:"version" bson:"version"`
	SourceLink      *string                    `json:"sourceLink" bson:"sourceLink"`
}

// Keep explicit nulls distinguishable from empty strings when validating a save.
type SaveOffering struct {
	ServiceOffering
	ImageURLs       []*string                   `json:"imageUrls"`
	Languages       []*string                   `json:"languages"`
	StaffAccountIDs []*string                   `json:"staffAccountIds"`
	SlotTemplates   []*shared.EventSlotTemplate `json:"slotTemplates"`
}
