package dto

import (
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/dto"
)

type ActivitySubEventResourceState struct {
	OwnerID                            string                                                     `json:"ownerId"`
	SubEventID                         string                                                     `json:"subEventId"`
	AssetOwnerUserID                   string                                                     `json:"assetOwnerUserId"`
	AssetAssignmentIDs                 map[string][]string                                        `json:"assetAssignmentIds"`
	AssetSettingsByType                map[string]map[string]shared.SubEventAssignedAssetSettings `json:"assetSettingsByType"`
	SupplyContributionEntriesByAssetID map[string][]shared.SubEventSupplyContributionEntry        `json:"supplyContributionEntriesByAssetId"`
	FallbackAssetCardsByType           map[string][]assets.AssetDetail                            `json:"fallbackAssetCardsByType"`
	ResourceMetricsByType              map[string]shared.SubEventResourceMetric                   `json:"resourceMetricsByType"`
}

type ActivitySubEventResourceScope struct {
	ViewerState   ActivitySubEventResourceState   `json:"viewerState"`
	VisibleStates []ActivitySubEventResourceState `json:"visibleStates"`
}
