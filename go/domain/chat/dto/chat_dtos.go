package dto

type ServiceRequest struct {
	ServiceContext string `json:"serviceContext"`
	EventID        string `json:"eventId"`
	SubEventID     string `json:"subEventId"`
	AssetID        string `json:"assetId"`
	TargetUserID   string `json:"targetUserId"`
	Title          string `json:"title"`
	LastMessage    string `json:"lastMessage"`
	CampaignID     string `json:"campaignId"`
	CaseID         string `json:"caseId"`
	AnnouncementID string `json:"announcementId"`
	CaseOfferID    string `json:"caseOfferId"`
}
