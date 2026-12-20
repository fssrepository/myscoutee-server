package dto

import "go.mongodb.org/mongo-driver/v2/bson"

type RateMenuItem struct {
	ID                  string  `json:"id"`
	UserID              string  `json:"userId"`
	SecondaryUserID     *string `json:"secondaryUserId"`
	Mode                string  `json:"mode"`
	Direction           string  `json:"direction"`
	SocialContext       *string `json:"socialContext"`
	BridgeUserID        *string `json:"bridgeUserId"`
	BridgeCount         *int32  `json:"bridgeCount"`
	ScoreGiven          float64 `json:"scoreGiven"`
	ScoreReceived       float64 `json:"scoreReceived"`
	EventName           string  `json:"eventName"`
	HappenedAt          string  `json:"happenedAt"`
	DistanceMetersExact *int32  `json:"distanceMetersExact"`
	Met                 bool    `json:"met"`
	RatingSnapshot      bson.M  `json:"ratingSnapshot"`
	CampaignID          *string `json:"campaignId"`
	RatingDomain        *string `json:"ratingDomain"`
}

type RateCounters struct {
	Regular map[string]int `json:"regular"`
	Social  map[string]int `json:"social"`
}

type ActivityRatePageResponse struct {
	RateCounters *RateCounters  `json:"rateCounters"`
	Items        []RateMenuItem `json:"items"`
	Total        int            `json:"total"`
	NextCursor   *string        `json:"nextCursor"`
	Users        []bson.M       `json:"users"`
	GameCounter  int32          `json:"gameCounter"`
}

type RateQuery struct {
	UserID             string  `json:"userId"`
	Mode               string  `json:"mode"`
	Direction          string  `json:"direction"`
	Sort               *string `json:"sort"`
	SortDirection      *string `json:"sortDirection"`
	SecondaryFilter    *string `json:"secondaryFilter"`
	SocialBadgeEnabled *bool   `json:"socialBadgeEnabled"`
	Cursor             *string `json:"cursor"`
	Limit              *int32  `json:"limit"`
	RangeStartISO      *string `json:"rangeStartIso"`
	RangeEndISO        *string `json:"rangeEndIso"`
	CampaignID         *string `json:"campaignId"`
}

type UserRateRecord struct {
	ID                  *string  `json:"id"`
	FromUserID          *string  `json:"fromUserId"`
	ToUserID            *string  `json:"toUserId"`
	Rate                *float64 `json:"rate"`
	Mode                *string  `json:"mode"`
	CreatedAtISO        *string  `json:"createdAtIso"`
	UpdatedAtISO        *string  `json:"updatedAtIso"`
	OwnerUserID         *string  `json:"ownerUserId"`
	DisplayID           *string  `json:"displayId"`
	DisplayDirection    *string  `json:"displayDirection"`
	SocialContext       *string  `json:"socialContext"`
	BridgeUserID        *string  `json:"bridgeUserId"`
	BridgeCount         *int32   `json:"bridgeCount"`
	ScoreGiven          *float64 `json:"scoreGiven"`
	ScoreReceived       *float64 `json:"scoreReceived"`
	EventName           *string  `json:"eventName"`
	HappenedAtISO       *string  `json:"happenedAtIso"`
	DistanceMetersExact *int32   `json:"distanceMetersExact"`
	RatingSnapshot      bson.M   `json:"ratingSnapshot"`
	CampaignID          *string  `json:"campaignId"`
}

type UserRatesSyncRequest struct {
	Rates []UserRateRecord `json:"rates"`
}

type UserRatesSyncResponse struct {
	SyncedRateIDs []string `json:"syncedRateIds"`
	FailedRateIDs []string `json:"failedRateIds"`
}
