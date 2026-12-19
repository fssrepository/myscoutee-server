package dto

type NavigatorContact struct {
	ID           string                   `json:"id" bson:"id"`
	UserID       string                   `json:"userId" bson:"userId"`
	Name         string                   `json:"name" bson:"name"`
	Initials     string                   `json:"initials" bson:"initials"`
	Gender       string                   `json:"gender" bson:"gender"`
	City         string                   `json:"city" bson:"city"`
	AvatarURL    string                   `json:"avatarUrl" bson:"avatarUrl"`
	Headline     string                   `json:"headline" bson:"headline"`
	CreatedAtISO string                   `json:"createdAtIso" bson:"createdAtIso"`
	UpdatedAtISO string                   `json:"updatedAtIso" bson:"updatedAtIso"`
	Methods      []NavigatorContactMethod `json:"methods" bson:"methods"`
}
type NavigatorContactMethod struct {
	ID    string `json:"id" bson:"id"`
	Type  string `json:"type" bson:"type"`
	Value string `json:"value" bson:"value"`
}
type ContactChatAccessCommand struct {
	Action  string `json:"action"`
	Version *int64 `json:"version"`
}
type ContactChatAccess struct {
	ID             string           `json:"id"`
	RequestedBy    string           `json:"requestedBy"`
	Status         string           `json:"status"`
	RequestedAtISO string           `json:"requestedAtIso"`
	DecidedAtISO   *string          `json:"decidedAtIso"`
	Version        *int64           `json:"version"`
	Contact        NavigatorContact `json:"contact"`
}
type ContactChatAccessSnapshot struct {
	Records      []ContactChatAccess `json:"records"`
	PendingCount int                 `json:"pendingCount"`
	Contacts     []NavigatorContact  `json:"contacts"`
}
