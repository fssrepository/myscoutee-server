package dto

type EventLeaderboardEntryUpsertRequest struct {
	ActorUserID  string `json:"actorUserId"`
	EventID      string `json:"eventId"`
	SubEventID   string `json:"subEventId"`
	GroupID      string `json:"groupId"`
	Mode         string `json:"mode"`
	MemberID     string `json:"memberId"`
	ScoreValue   *int32 `json:"scoreValue"`
	Note         string `json:"note"`
	HomeMemberID string `json:"homeMemberId"`
	AwayMemberID string `json:"awayMemberId"`
	HomeScore    *int32 `json:"homeScore"`
	AwayScore    *int32 `json:"awayScore"`
}

type EventTournamentGroup struct {
	ID                    string                                   `json:"id"`
	Name                  string                                   `json:"name"`
	Source                string                                   `json:"source"`
	CapacityMin           int32                                    `json:"capacityMin"`
	CapacityMax           int32                                    `json:"capacityMax"`
	MembersAccepted       int32                                    `json:"membersAccepted"`
	MembersPending        int32                                    `json:"membersPending"`
	MemberOwnerType       string                                   `json:"memberOwnerType"`
	MemberOwnerID         string                                   `json:"memberOwnerId"`
	ViewerAccepted        bool                                     `json:"viewerAccepted"`
	ResourceMetricsByType map[string]EventTournamentResourceMetric `json:"resourceMetricsByType"`
}

type EventTournamentResourceMetric struct {
	Accepted    int32 `json:"accepted"`
	Pending     int32 `json:"pending"`
	CapacityMin int32 `json:"capacityMin"`
	CapacityMax int32 `json:"capacityMax"`
}

type EventTournamentStage struct {
	SubEventID      string                 `json:"subEventId"`
	Title           string                 `json:"title"`
	Description     string                 `json:"description"`
	Location        string                 `json:"location"`
	StartAt         string                 `json:"startAt"`
	EndAt           string                 `json:"endAt"`
	StageNumber     int32                  `json:"stageNumber"`
	StageStatus     string                 `json:"stageStatus"`
	LeaderboardType string                 `json:"leaderboardType"`
	AdvancePerGroup int32                  `json:"advancePerGroup"`
	Groups          []EventTournamentGroup `json:"groups"`
}

type EventTournamentGroupsState struct {
	EventID   string                 `json:"eventId"`
	Title     string                 `json:"title"`
	Subtitle  string                 `json:"subtitle"`
	CanManage bool                   `json:"canManage"`
	Stages    []EventTournamentStage `json:"stages"`
}

type EventTournamentGroupUpsertRequest struct {
	ActorUserID string `json:"actorUserId"`
	EventID     string `json:"eventId"`
	SlotID      string `json:"slotId"`
	SubEventID  string `json:"subEventId"`
	GroupID     string `json:"groupId"`
	Name        string `json:"name"`
	CapacityMin *int32 `json:"capacityMin"`
	CapacityMax *int32 `json:"capacityMax"`
}

type EventTournamentGroupDeleteRequest struct {
	ActorUserID string `json:"actorUserId"`
	EventID     string `json:"eventId"`
	SlotID      string `json:"slotId"`
	SubEventID  string `json:"subEventId"`
	GroupID     string `json:"groupId"`
}

type EventLeaderboardMember struct {
	MemberID   string  `json:"memberId"`
	MemberName string  `json:"memberName"`
	Initials   string  `json:"initials"`
	AvatarURL  *string `json:"avatarUrl"`
}

type EventLeaderboardScoreEntry struct {
	ID          string `json:"id"`
	MemberID    string `json:"memberId"`
	Value       int32  `json:"value"`
	Note        string `json:"note"`
	CreatedAtMs int64  `json:"createdAtMs"`
}

type EventLeaderboardFifaMatch struct {
	ID           string `json:"id"`
	HomeMemberID string `json:"homeMemberId"`
	AwayMemberID string `json:"awayMemberId"`
	HomeScore    int32  `json:"homeScore"`
	AwayScore    int32  `json:"awayScore"`
	Note         string `json:"note"`
	CreatedAtMs  int64  `json:"createdAtMs"`
}

type EventLeaderboardScoreStandingRow struct {
	MemberID         string `json:"memberId"`
	MemberName       string `json:"memberName"`
	Total            int32  `json:"total"`
	Updates          int32  `json:"updates"`
	PositionLabel    string `json:"positionLabel"`
	ParticipantState string `json:"participantState"`
}

type EventLeaderboardFifaStandingRow struct {
	MemberID         string `json:"memberId"`
	MemberName       string `json:"memberName"`
	Points           int32  `json:"points"`
	Played           int32  `json:"played"`
	Wins             int32  `json:"wins"`
	Draws            int32  `json:"draws"`
	Losses           int32  `json:"losses"`
	GoalsFor         int32  `json:"goalsFor"`
	GoalsAgainst     int32  `json:"goalsAgainst"`
	GoalDiff         int32  `json:"goalDiff"`
	PositionLabel    string `json:"positionLabel"`
	ParticipantState string `json:"participantState"`
}

type EventLeaderboardGroup struct {
	GroupID            string                             `json:"groupId"`
	Title              string                             `json:"title"`
	MemberCount        int32                              `json:"memberCount"`
	AdvancePerGroup    int32                              `json:"advancePerGroup"`
	AdvancingMemberIDs []string                           `json:"advancingMemberIds"`
	Members            []EventLeaderboardMember           `json:"members"`
	ScoreEntries       []EventLeaderboardScoreEntry       `json:"scoreEntries"`
	FifaMatches        []EventLeaderboardFifaMatch        `json:"fifaMatches"`
	ScoreRows          []EventLeaderboardScoreStandingRow `json:"scoreRows"`
	FifaRows           []EventLeaderboardFifaStandingRow  `json:"fifaRows"`
}

type EventLeaderboardState struct {
	EventID         string                  `json:"eventId"`
	SubEventID      string                  `json:"subEventId"`
	Title           string                  `json:"title"`
	LeaderboardType string                  `json:"leaderboardType"`
	Groups          []EventLeaderboardGroup `json:"groups"`
}
