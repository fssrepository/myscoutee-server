package dto

import media "github.com/fssrepository/myscoutee-base/server/go/domain/media/dto"

type IdeaPostSave struct {
	ActorUserID      string                           `json:"actorUserId"`
	ID               string                           `json:"id"`
	ContentKey       string                           `json:"contentKey"`
	Lang             string                           `json:"lang"`
	Title            string                           `json:"title"`
	Excerpt          string                           `json:"excerpt"`
	ContentHTML      string                           `json:"contentHtml"`
	ImageURL         string                           `json:"imageUrl"`
	ImageURLs        []string                         `json:"imageUrls"`
	RemovedImageURLs []string                         `json:"removedImageUrls"`
	Featured         bool                             `json:"featured"`
	Published        *bool                            `json:"published"`
	SubmittedAtISO   string                           `json:"submittedAtIso"`
	ImageDetails     map[string]media.ImageDetailsDTO `json:"imageDetails"`
}
