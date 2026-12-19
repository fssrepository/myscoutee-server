package document

type EventExploreFilters struct {
	FriendsOnly   bool   `json:"friendsOnly" bson:"friendsOnly"`
	OpenSpotsOnly bool   `json:"openSpotsOnly" bson:"openSpotsOnly"`
	Topic         string `json:"topic" bson:"topic"`
	Mode          string `json:"mode" bson:"mode"`
	FollowedOnly  bool   `json:"followedOnly" bson:"followedOnly"`
}

type UserPageFilterPreferences struct {
	ID        string              `bson:"_id"`
	UserID    string              `bson:"userId"`
	PageKey   string              `bson:"pageKey"`
	Filters   EventExploreFilters `bson:"filters"`
	UpdatedAt string              `bson:"updatedAt"`
}
