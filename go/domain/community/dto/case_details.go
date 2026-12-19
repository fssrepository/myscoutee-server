package dto

import shared "github.com/fssrepository/myscoutee-server/go/common/dto"

type BoardTask struct {
	ID, Title, Status                          string
	Description, StartAtIso, EndAtIso          *string
	AssigneeAccountIDs, DependsOnIDs, OfferIDs []string
}

type CaseCommand struct {
	Action                         string
	Version                        *int64
	MemberAccountIDs               []string
	ProviderAccountID, ServiceID   *string
	OfferID, TaskID, Currency      string
	Amount                         *float64
	Note, WorkPolicy, RefundPolicy *string
	WorkPolicies, RefundPolicies   []*shared.PolicyItem
	Task                           *BoardTask
}
