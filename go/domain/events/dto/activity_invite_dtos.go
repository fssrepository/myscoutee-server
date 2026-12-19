package dto

type InviteCandidatesRequest struct {
	OwnerID               string   `json:"ownerId"`
	OwnerType             string   `json:"ownerType"`
	ParentOwnerID         string   `json:"parentOwnerId"`
	ParentOwnerType       string   `json:"parentOwnerType"`
	Sort                  string   `json:"sort"`
	Page                  int32    `json:"page"`
	PageSize              *int32   `json:"pageSize"`
	ExistingMemberUserIDs []string `json:"existingMemberUserIds"`
	PendingInviteUserIDs  []string `json:"pendingInviteUserIds"`
	Purpose               string   `json:"purpose"`
}
