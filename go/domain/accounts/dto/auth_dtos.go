package dto

import "github.com/fssrepository/myscoutee-base/server/go/common/util"

type UserFilterPreferencesRequest struct {
	UserID            string                     `json:"userId"`
	FilterPreferences *UserGameFilterPreferences `json:"filterPreferences"`
}

type UserGameFilterPreferences struct {
	AgeMin              *int32   `json:"ageMin" bson:"ageMin"`
	AgeMax              *int32   `json:"ageMax" bson:"ageMax"`
	HeightMinCm         *int32   `json:"heightMinCm" bson:"heightMinCm"`
	HeightMaxCm         *int32   `json:"heightMaxCm" bson:"heightMaxCm"`
	Interests           []string `json:"interests" bson:"interests"`
	Values              []string `json:"values" bson:"values"`
	Physiques           []string `json:"physiques" bson:"physiques"`
	Languages           []string `json:"languages" bson:"languages"`
	Genders             []string `json:"genders" bson:"genders"`
	Horoscopes          []string `json:"horoscopes" bson:"horoscopes"`
	TraitLabels         []string `json:"traitLabels" bson:"traitLabels"`
	Smoking             []string `json:"smoking" bson:"smoking"`
	Drinking            []string `json:"drinking" bson:"drinking"`
	Workout             []string `json:"workout" bson:"workout"`
	Pets                []string `json:"pets" bson:"pets"`
	FamilyPlans         []string `json:"familyPlans" bson:"familyPlans"`
	Children            []string `json:"children" bson:"children"`
	LoveStyles          []string `json:"loveStyles" bson:"loveStyles"`
	CommunicationStyles []string `json:"communicationStyles" bson:"communicationStyles"`
	SexualOrientations  []string `json:"sexualOrientations" bson:"sexualOrientations"`
	Religions           []string `json:"religions" bson:"religions"`
}

func (p *UserGameFilterPreferences) Normalize() {
	p.Interests = util.TrimmedStrings(p.Interests)
	p.Values = util.TrimmedStrings(p.Values)
	p.Physiques = util.TrimmedStrings(p.Physiques)
	p.Languages = util.TrimmedStrings(p.Languages)
	p.Genders = util.TrimmedStrings(p.Genders)
	p.Horoscopes = util.TrimmedStrings(p.Horoscopes)
	p.TraitLabels = util.TrimmedStrings(p.TraitLabels)
	p.Smoking = util.TrimmedStrings(p.Smoking)
	p.Drinking = util.TrimmedStrings(p.Drinking)
	p.Workout = util.TrimmedStrings(p.Workout)
	p.Pets = util.TrimmedStrings(p.Pets)
	p.FamilyPlans = util.TrimmedStrings(p.FamilyPlans)
	p.Children = util.TrimmedStrings(p.Children)
	p.LoveStyles = util.TrimmedStrings(p.LoveStyles)
	p.CommunicationStyles = util.TrimmedStrings(p.CommunicationStyles)
	p.SexualOrientations = util.TrimmedStrings(p.SexualOrientations)
	p.Religions = util.TrimmedStrings(p.Religions)
}

type UserFeedbackSubmitRequest struct {
	UserID   string `json:"userId"`
	Category string `json:"category"`
	Subject  string `json:"subject"`
	Details  string `json:"details"`
}

type UserReportUserSubmitRequest struct {
	UserID          string `json:"userId"`
	Handle          string `json:"handle"`
	Reason          string `json:"reason"`
	Details         string `json:"details"`
	TargetUserID    string `json:"targetUserId"`
	MemberEntryID   string `json:"memberEntryId"`
	EventID         string `json:"eventId"`
	EventTitle      string `json:"eventTitle"`
	EventStartAtISO string `json:"eventStartAtIso"`
	SourceType      string `json:"sourceType"`
	SourceID        string `json:"sourceId"`
	SourceText      string `json:"sourceText"`
	ChatID          string `json:"chatId"`
	MessageID       string `json:"messageId"`
	AssetID         string `json:"assetId"`
	AssetType       string `json:"assetType"`
}
