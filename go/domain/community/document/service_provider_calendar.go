package document

import events "github.com/fssrepository/myscoutee-server/go/domain/events/dto"

type Appointment struct {
	ID                 string                     `json:"id" bson:"_id"`
	CaseID             string                     `json:"caseId" bson:"caseId"`
	ServiceID          string                     `json:"serviceId" bson:"serviceId"`
	ProviderAccountID  string                     `json:"providerAccountId" bson:"providerAccountId"`
	CustomerAccountID  string                     `json:"customerAccountId" bson:"customerAccountId"`
	SlotID             string                     `json:"slotId" bson:"slotId"`
	SlotTemplateID     string                     `json:"slotTemplateId" bson:"slotTemplateId"`
	StartAtISO         string                     `json:"startAtIso" bson:"startAtIso"`
	EndAtISO           string                     `json:"endAtIso" bson:"endAtIso"`
	Status             string                     `json:"status" bson:"status"`
	Amount             float64                    `json:"amount" bson:"amount"`
	Currency           string                     `json:"currency" bson:"currency"`
	PricingSummaryRows []events.PricingSummaryRow `json:"pricingSummaryRows" bson:"pricingSummaryRows"`
	CreatedAtISO       string                     `json:"createdAtIso" bson:"createdAtIso"`
	UpdatedAtISO       string                     `json:"updatedAtIso" bson:"updatedAtIso"`
	AlternateID        string                     `json:"-" bson:"id,omitempty"`
}
type Calendar struct {
	Appointments []Appointment `bson:"appointments"`
	Operation    *string       `bson:"lastOperationId"`
	Signature    *string       `bson:"lastOperationSignature"`
	Version      *int64        `bson:"version"`
}
