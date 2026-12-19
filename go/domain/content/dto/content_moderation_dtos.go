package dto

type ModerationSettings struct {
	Enabled      *bool    `json:"enabled" bson:"enabled"`
	AutoApprove  bool     `json:"autoApprove" bson:"autoApprove"`
	DelayMinutes int32    `json:"delayMinutes" bson:"delayMinutes"`
	Categories   []string `json:"categories" bson:"categories"`
}
type SaveSettings struct {
	AdminUserID      string              `json:"adminUserId"`
	ExpectedRevision int64               `json:"expectedRevision"`
	Settings         *ModerationSettings `json:"settings"`
}
type Decision struct {
	AdminUserID     string `json:"adminUserId"`
	CommandID       string `json:"commandId"`
	ExpectedVersion int64  `json:"expectedVersion"`
	Status          string `json:"status"`
	Message         string `json:"message"`
}
type Reviewer struct{ ID, Name, Initials string }
