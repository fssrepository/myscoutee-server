package dto

type MingleActionRequest struct {
	EventID          *string `json:"eventId"`
	Action           *string `json:"action"`
	ExpectedRevision *int32  `json:"expectedRevision"`
}

type MingleParticipant struct {
	UserID    string  `json:"userId"`
	Name      string  `json:"name"`
	Initials  string  `json:"initials"`
	AvatarURL *string `json:"avatarUrl"`
}

type MingleTable struct {
	TableNumber   int                 `json:"tableNumber"`
	SubEventID    string              `json:"subEventId"`
	MemberOwnerID string              `json:"memberOwnerId"`
	Participants  []MingleParticipant `json:"participants"`
}

type MingleState struct {
	EventID           string        `json:"eventId"`
	EventTitle        string        `json:"eventTitle"`
	Status            string        `json:"status"`
	RoundNumber       int           `json:"roundNumber"`
	PlannedRounds     int           `json:"plannedRounds"`
	PhaseStartedAtISO *string       `json:"phaseStartedAtIso"`
	PhaseEndsAtISO    *string       `json:"phaseEndsAtIso"`
	RemainingSeconds  int64         `json:"remainingSeconds"`
	TableNumber       *int          `json:"tableNumber"`
	Tables            []MingleTable `json:"tables"`
	CanManage         bool          `json:"canManage"`
	WaitingForTable   bool          `json:"waitingForTable"`
	Revision          int           `json:"revision"`
}
