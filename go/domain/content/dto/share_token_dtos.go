package dto

type ShareTokenCreateRequest struct {
	Kind        string `json:"kind"`
	EntityID    string `json:"entityId"`
	AssetType   string `json:"assetType"`
	OwnerUserID string `json:"ownerUserId"`
}
