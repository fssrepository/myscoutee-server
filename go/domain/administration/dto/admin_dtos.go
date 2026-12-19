package dto

type AdminUser struct {
	ID       string   `json:"id"`
	Name     string   `json:"name"`
	Initials string   `json:"initials"`
	Email    string   `json:"email"`
	Headline string   `json:"headline"`
	About    string   `json:"about"`
	Images   []string `json:"images"`
}

type AdminActionRequest struct {
	AdminUserID string `json:"adminUserId"`
	Message     string `json:"message"`
	ReportID    string `json:"reportId"`
	Resolved    *bool  `json:"resolved"`
}

type AdminMonitoringState struct {
	GeneratedAtIso string                    `json:"generatedAtIso"`
	Source         string                    `json:"source"`
	Health         string                    `json:"health"`
	FilterCounts   map[string]int            `json:"filterCounts"`
	Categories     []AdminMonitoringCategory `json:"categories"`
}

type AdminMonitoringCategory struct {
	Key        string                `json:"key"`
	LabelKey   string                `json:"labelKey"`
	SummaryKey string                `json:"summaryKey"`
	Icon       string                `json:"icon"`
	Tone       string                `json:"tone"`
	Health     string                `json:"health"`
	Total      int64                 `json:"total"`
	Nodes      []AdminMonitoringNode `json:"nodes"`
	Edges      []AdminMonitoringEdge `json:"edges"`
}

type AdminMonitoringNode struct {
	ID       string                  `json:"id"`
	LabelKey string                  `json:"labelKey"`
	Icon     string                  `json:"icon"`
	Kind     string                  `json:"kind"`
	Tone     string                  `json:"tone"`
	Metrics  []AdminMonitoringMetric `json:"metrics"`
}

type AdminMonitoringMetric struct {
	Key        string                           `json:"key"`
	LabelKey   string                           `json:"labelKey"`
	Value      int64                            `json:"value"`
	ValueLabel string                           `json:"valueLabel"`
	Tone       string                           `json:"tone"`
	Status     string                           `json:"status"`
	DetailRows []AdminMonitoringMetricDetailRow `json:"detailRows"`
}

type AdminMonitoringMetricDetailRow struct {
	Key        string `json:"key"`
	LabelKey   string `json:"labelKey"`
	ValueLabel string `json:"valueLabel"`
	Tone       string `json:"tone"`
}

type AdminMonitoringEdge struct {
	From     string `json:"from"`
	To       string `json:"to"`
	LabelKey string `json:"labelKey"`
	Tone     string `json:"tone"`
	Volume   int64  `json:"volume"`
}

type AdminStatsDashboard struct {
	GeneratedAtIso   string                    `json:"generatedAtIso"`
	Source           string                    `json:"source"`
	HealthScore      int64                     `json:"healthScore"`
	HealthLabelKey   string                    `json:"healthLabelKey"`
	HealthSummaryKey string                    `json:"healthSummaryKey"`
	Kpis             []AdminStatsMetric        `json:"kpis"`
	Segments         []AdminStatsSegment       `json:"segments"`
	Attention        []AdminStatsBreakdownItem `json:"attention"`
	TopCities        []AdminStatsBreakdownItem `json:"topCities"`
	TopTopics        []AdminStatsBreakdownItem `json:"topTopics"`
	Timeline         []AdminStatsTimelinePoint `json:"timeline"`
	EventTypes       []AdminStatsBreakdownItem `json:"eventTypes"`
	ActivityMix      []AdminStatsBreakdownItem `json:"activityMix"`
	Graph            AdminStatsGraph           `json:"graph"`
}

type AdminStatsGraph struct {
	HealthScore    int64                          `json:"healthScore"`
	HealthLabelKey string                         `json:"healthLabelKey"`
	InsightKey     string                         `json:"insightKey"`
	Metrics        []AdminStatsMetric             `json:"metrics"`
	BridgeUsers    []AdminStatsBreakdownItem      `json:"bridgeUsers"`
	Communities    []AdminStatsBreakdownItem      `json:"communities"`
	Signals        []AdminStatsBreakdownItem      `json:"signals"`
	Timeline       []AdminStatsGraphTimelinePoint `json:"timeline"`
}

type AdminStatsGraphTimelinePoint struct {
	DateKey        string `json:"dateKey"`
	Label          string `json:"label"`
	ActiveEdges    int64  `json:"activeEdges"`
	NewEdges       int64  `json:"newEdges"`
	RecurringEdges int64  `json:"recurringEdges"`
	WeakTies       int64  `json:"weakTies"`
	BridgeUsers    int64  `json:"bridgeUsers"`
	Communities    int64  `json:"communities"`
	NetworkQuality int64  `json:"networkQuality"`
	ClusterQuality int64  `json:"clusterQuality"`
}

type AdminStatsMetric struct {
	Key        string  `json:"key"`
	LabelKey   string  `json:"labelKey"`
	Value      int64   `json:"value"`
	ValueLabel string  `json:"valueLabel"`
	CaptionKey *string `json:"captionKey"`
	Caption    *string `json:"caption"`
	Icon       string  `json:"icon"`
	Tone       string  `json:"tone"`
	Percent    int64   `json:"percent"`
}

type AdminStatsSegment struct {
	Key           string                    `json:"key"`
	LabelKey      string                    `json:"labelKey"`
	Icon          string                    `json:"icon"`
	Total         int64                     `json:"total"`
	HealthPercent int64                     `json:"healthPercent"`
	SummaryKey    string                    `json:"summaryKey"`
	Summary       *string                   `json:"summary"`
	Items         []AdminStatsBreakdownItem `json:"items"`
}

type AdminStatsBreakdownItem struct {
	Key      string  `json:"key"`
	LabelKey string  `json:"labelKey"`
	Label    *string `json:"label"`
	Value    int64   `json:"value"`
	Total    int64   `json:"total"`
	Icon     string  `json:"icon"`
	Tone     string  `json:"tone"`
}

type AdminStatsTimelinePoint struct {
	DateKey       string `json:"dateKey"`
	Label         string `json:"label"`
	Registrations int64  `json:"registrations"`
	ActiveUsers   int64  `json:"activeUsers"`
	Ratings       int64  `json:"ratings"`
	Events        int64  `json:"events"`
	Assets        int64  `json:"assets"`
	Messages      int64  `json:"messages"`
	Moderation    int64  `json:"moderation"`
}
