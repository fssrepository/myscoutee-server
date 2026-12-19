package dto

import "github.com/fssrepository/myscoutee-base/server/go/domain/help/document"

type RevisionSave struct {
	ActorUserID    string                       `json:"actorUserId"`
	BaseRevisionID string                       `json:"baseRevisionId"`
	ContextKey     string                       `json:"contextKey"`
	Lang           string                       `json:"lang"`
	Title          string                       `json:"title"`
	Summary        string                       `json:"summary"`
	Description    string                       `json:"description"`
	HeaderColor    string                       `json:"headerColor"`
	Presentation   string                       `json:"presentation"`
	Sections       []document.HelpCenterSection `json:"sections"`
}
