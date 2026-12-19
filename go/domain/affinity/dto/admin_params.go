package dto

type AdminParamField struct {
	Key         string   `json:"key"`
	NumberValue *float64 `json:"numberValue"`
	TextValue   string   `json:"textValue"`
}
type AdminParamsRequest struct {
	AdminUserID string            `json:"adminUserId"`
	SectionKey  string            `json:"sectionKey"`
	Fields      []AdminParamField `json:"fields"`
	Summary     string            `json:"summary"`
	Version     int32             `json:"version"`
}
