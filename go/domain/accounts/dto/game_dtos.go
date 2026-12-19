package dto

import "go.mongodb.org/mongo-driver/v2/bson"

type UserGameCardsQueryRequest struct {
	Mode                  string                     `json:"mode"`
	LeftQuery             string                     `json:"leftQuery"`
	RightQuery            string                     `json:"rightQuery"`
	FilterPreferences     *UserGameFilterPreferences `json:"filterPreferences"`
	Cursor                string                     `json:"cursor"`
	PageSize              *int32                     `json:"pageSize"`
	ExcludedCardUserIDs   []string                   `json:"excludedCardUserIds"`
	ExcludedSocialCardIDs []string                   `json:"excludedSocialCardIds"`
}

type UserGameSocialCard struct {
	ID              string  `json:"id"`
	UserID          string  `json:"userId"`
	SecondaryUserID *string `json:"secondaryUserId"`
	SocialContext   *string `json:"socialContext"`
	BridgeUserID    *string `json:"bridgeUserId"`
	BridgeCount     *int32  `json:"bridgeCount"`
	EventName       *string `json:"eventName"`
}

type UserGameCardsQueryResponse struct {
	FilterCount int                  `json:"filterCount"`
	CardUserIDs []string             `json:"cardUserIds"`
	NextCursor  *string              `json:"nextCursor"`
	Users       []bson.M             `json:"users"`
	SocialCards []UserGameSocialCard `json:"socialCards"`
}
