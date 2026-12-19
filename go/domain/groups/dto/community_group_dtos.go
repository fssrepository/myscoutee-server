package dto

import shared "github.com/fssrepository/myscoutee-server/go/common/dto"

type KnownGroup struct {
	ID       string `json:"id"`
	Revision string `json:"revision"`
}
type Query struct {
	Bucket     string       `json:"bucket"`
	Category   string       `json:"category"`
	Sort       string       `json:"sort"`
	Limit      int32        `json:"limit"`
	KnownItems []KnownGroup `json:"knownItems"`
	TailID     string       `json:"tailId"`
	Cursor     string       `json:"-"`
}

type Save struct {
	ID          string       `json:"id"`
	Name        string       `json:"name"`
	Description string       `json:"description"`
	ImageURL    *string      `json:"imageUrl"`
	Category    string       `json:"category"`
	Visibility  string       `json:"visibility"`
	HideMembers bool         `json:"hideMembers"`
	Policy      *GroupPolicy `json:"policy"`
	Version     *int64       `json:"version"`
	GroupType   *string      `json:"groupType"`
}

type GroupPolicy struct {
	Workspace       bool                 `json:"workspace"`
	Enabled         bool                 `json:"enabled"`
	RequiredFields  []string             `json:"requiredFields"`
	PoliciesEnabled bool                 `json:"policiesEnabled"`
	Policies        []*shared.PolicyItem `json:"policies"`
}
