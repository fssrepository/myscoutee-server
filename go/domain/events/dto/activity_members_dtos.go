package dto

import "go.mongodb.org/mongo-driver/v2/bson"

type MembersReplaceRequest struct {
	Owner      MemberOwner `json:"owner"`
	Members    []bson.M    `json:"members"`
	EventID    string      `json:"eventId"`
	SubEventID string      `json:"subEventId"`
}

type MemberOwner struct {
	Kind string `json:"ownerType"`
	ID   string `json:"ownerId"`
}
type KnownMember struct {
	ID       string `json:"id"`
	Revision string `json:"revision"`
}
type MembersRequest struct {
	Owner          MemberOwner   `json:"owner"`
	Known          []KnownMember `json:"knownItems"`
	UserIDs        []string      `json:"userIds"`
	TargetUserID   string        `json:"targetUserId"`
	Action         string        `json:"action"`
	TargetMemberID string        `json:"targetMemberId"`
	EventID        string        `json:"eventId"`
	SubEventID     string        `json:"subEventId"`
	AssetRequestID string        `json:"assetRequestId"`
}
type SummariesRequest struct {
	Owners []MemberOwner `json:"owners"`
}
