package service

// Keep the field order, limits and defaults aligned with AdminParamsService and AffinityConfig.
type paramField struct {
	key, group, unit string
	initial          float64
	min, max         int32
}
type paramSection struct {
	key    string
	paths  []string
	fields []paramField
}

var paramSections = []paramSection{
	{"matching", []string{"rating", "evidence", "ownerContext"}, []paramField{
		{"rating.singleMutual", "ratings", "x", 10, 0, 0},
		{"rating.singleOneSided", "ratings", "x", 2, 0, 0},
		{"rating.pairOutsideNetwork", "ratings", "x", 2, 0, 0},
		{"rating.pairInsideNetwork", "ratings", "x", 5, 0, 0},
		{"evidence.mutualSingle", "evidence", "x", 1, 0, 0},
		{"evidence.singleOneSided", "evidence", "x", 0, 0, 0},
		{"evidence.pairOutsideNetwork", "evidence", "x", 0.3, 0, 0},
		{"evidence.pairInsideNetwork", "evidence", "x", 0.7, 0, 0},
		{"evidence.met", "evidence", "x", 0.5, 0, 0},
		{"ownerContext", "network", "x", 3, 0, 0},
	}},
	{"profile", []string{"profileRules", "impressionRules", "absolute.user"}, []paramField{
		{"absolute.user.profileTokens", "absolute.user", "pts", 97, 0, 0},
		{"absolute.user.profileDetailTokens", "absolute.user", "pts", 97, 0, 0},
		{"absolute.user.experienceTokens", "absolute.user", "pts", 97, 0, 0},
		{"absolute.user.impressionTokens", "absolute.user", "pts", 97, 0, 0},
		{"absolute.user.age", "absolute.user", "pts", 17, 0, 0},
		{"absolute.user.height", "absolute.user", "pts", 11, 0, 0},
		{"absolute.user.completion", "absolute.user", "pts", 13, 0, 0},
		{"absolute.user.impressionAverageRating", "impressions", "pts", 29, 0, 0},
		{"absolute.user.impressionPeopleMet", "impressions", "pts", 43, 0, 0},
		{"absolute.user.impressionTotalEvents", "impressions", "pts", 37, 0, 0},
		{"absolute.user.impressionRepeatCount", "impressions", "pts", 53, 0, 0},
		{"absolute.user.impressionNoShowPenalty", "impressions", "pts", 71, 0, 0},
		{"absolute.user.impressionTraitPercent", "traits", "pts", 7, 0, 0},
		{"absolute.user.impressionTraitEvidenceCount", "traits", "pts", 23, 0, 0},
	}},
	{"events", []string{"absolute.event", "boost.event"}, []paramField{
		{"absolute.event.contentTokens", "affinity", "pts", 89, 0, 0},
		{"absolute.event.participantAffinity", "affinity", "x", 1, 0, 0},
		{"boost.event.rating", "boost", "pts", 29, 0, 0},
		{"boost.event.acceptedMembers", "boost", "pts", 19, 0, 0},
		{"boost.event.pendingMembers", "boost", "pts", 11, 0, 0},
		{"boost.event.capacityAvailable", "boost", "pts", 7, 0, 0},
		{"boost.event.freshness", "boost", "pts", 5, 0, 0},
		{"boost.event.hostConfidence", "boost", "x", 0.25, 0, 0},
	}},
	{"assets", []string{"absolute.asset", "boost.asset"}, []paramField{
		{"absolute.asset.contentTokens", "affinity", "pts", 83, 0, 0},
		{"absolute.asset.ownerAffinity", "affinity", "x", 1, 0, 0},
		{"boost.asset.capacityAvailable", "boost", "pts", 7, 0, 0},
		{"boost.asset.quantity", "boost", "pts", 11, 0, 0},
		{"boost.asset.requestCount", "boost", "pts", 13, 0, 0},
		{"boost.asset.freshness", "boost", "pts", 3, 0, 0},
		{"boost.asset.ownerConfidence", "boost", "x", 0.25, 0, 0},
	}},
	{"discovery", []string{"distance"}, []paramField{
		{"distance.multiplier", "distance", "pts", 5, 0, 0},
		{"distance.maxMeters", "distance", "m", 50000, 0, 1000000},
		{"distance.strategy", "distance", "", 0, 0, 0},
	}},
	{"notifications", []string{"notifications"}, []paramField{
		{"notifications.firebaseWindowStartHour", "firebase", "h", 8, 0, 23},
		{"notifications.firebaseWindowEndHour", "firebase", "h", 22, 0, 23},
		{"notifications.maxWorkers", "delivery", "", 4, 1, 64},
		{"notifications.maxRetries", "retry", "", 5, 0, 20},
		{"notifications.initialBackoffSeconds", "retry", "s", 30, 1, 86400},
		{"notifications.collapseWindowSeconds", "collapse", "s", 300, 0, 86400},
		{"notifications.multicastThreshold", "delivery", "", 3, 1, 1000},
		{"notifications.topicThreshold", "delivery", "", 250, 1, 1000000},
	}},
	{"jobs", []string{"jobs"}, []paramField{
		{"jobs.userChangedDebounceSeconds", "debounce", "s", 300, 0, 86400},
		{"jobs.eventChangedDebounceSeconds", "debounce", "s", 180, 0, 86400},
		{"jobs.eventMembersChangedDebounceSeconds", "debounce", "s", 300, 0, 86400},
		{"jobs.assetChangedDebounceSeconds", "debounce", "s", 180, 0, 86400},
		{"jobs.assetRequestsChangedDebounceSeconds", "debounce", "s", 180, 0, 86400},
		{"jobs.configChangedDebounceSeconds", "debounce", "s", 900, 0, 86400},
		{"jobs.workerPollDelayMs", "worker", "ms", 60000, 100, 3600000},
		{"jobs.batchSize", "worker", "", 50, 1, 10000},
		{"jobs.leaseDurationSeconds", "worker", "s", 600, 1, 86400},
		{"jobs.process.eventSchedulerPollDelayMs", "processes", "ms", 1800000, 1000, 86400000},
		{"jobs.process.autoInviterCadenceMs", "processes", "ms", 7200000, 60000, 86400000},
		{"jobs.process.notificationOutboxPollDelayMs", "processes", "ms", 60000, 1000, 3600000},
		{"jobs.process.accountPurgeWindowDays", "processes", "d", 30, 1, 365},
		{"jobs.policy.autoInviterScope", "policy", "", 0, 0, 0},
		{"jobs.policy.tournamentStart", "policy", "", 0, 0, 0},
		{"jobs.policy.stageProgression", "policy", "", 0, 0, 0},
	}},
}
