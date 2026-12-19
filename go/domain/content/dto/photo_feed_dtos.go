package dto

import (
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
)

type FeedCreate struct {
	UserID       string                           `json:"userId"`
	ID           string                           `json:"id"`
	ImageURLs    []string                         `json:"imageUrls"`
	ImageDetails map[string]media.ImageDetailsDTO `json:"imageDetails"`
}
type FeedSync struct {
	UserID      string   `json:"userId"`
	PageSize    int32    `json:"pageSize"`
	Cursor      string   `json:"cursor"`
	Status      string   `json:"status"`
	SeenPostIDs []string `json:"seenPostIds"`
	PostIDs     []string `json:"postIds"`
}
type FeedCursor struct {
	Bucket           int
	CreatedAtISO, ID string
}
type FeedEventOption struct {
	Event      media.ImageEventReference `json:"event"`
	ImageURL   string                    `json:"imageUrl"`
	StartAtISO string                    `json:"startAtIso"`
}
type FeedEventPage struct {
	Items      []FeedEventOption `json:"items"`
	Total      int               `json:"total"`
	NextCursor *string           `json:"nextCursor"`
}
type FeedPage struct {
	Items      []bson.M `json:"items"`
	Total      int64    `json:"total"`
	NextCursor *string  `json:"nextCursor"`
	Context    bson.M   `json:"context"`
}
