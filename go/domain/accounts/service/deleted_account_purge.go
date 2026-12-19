package service

import (
	"context"

	"go.mongodb.org/mongo-driver/v2/mongo"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/common/config"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	content "github.com/fssrepository/myscoutee-server/go/domain/content/service"
	email "github.com/fssrepository/myscoutee-server/go/domain/email/service"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	integrations "github.com/fssrepository/myscoutee-server/go/domain/integrations/service"
	operator "github.com/fssrepository/myscoutee-server/go/domain/operator/service"
	platform "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
)

type ProductPurge struct {
	integrations.ParticipantRecords
}

func (ProductPurge) Scope(ctx context.Context, db *mongo.Database, group *string) (accounts.PurgeScope, error) {
	workspaces, err := platform.WorkspaceBaseIDs(ctx, db)
	if err != nil {
		return accounts.PurgeScope{}, err
	}
	jobs, err := config.Parameters(ctx, db, group, "jobs")
	if err != nil {
		return accounts.PurgeScope{}, err
	}
	days := 30
	if v := jobs["accountPurgeWindowDays"]; v != nil {
		days = accounts.Count(v)
	}
	return accounts.PurgeScope{Days: days, WorkspaceGroups: workspaces}, nil
}

func (ProductPurge) BeforeChat(ctx context.Context, p *accounts.PurgeContext) error {
	if err := p.Mark(ctx, "owned-events"); err != nil {
		return err
	}
	if err := events.PurgeOwnedEvents(ctx, p); err != nil {
		return err
	}
	if err := p.Mark(ctx, "owned-assets"); err != nil {
		return err
	}
	ids, err := assets.PurgeOwnedMedia(ctx, p)
	if err != nil {
		return err
	}
	if err = events.PurgeMemberships(ctx, p.DB, "asset", p.Job.OwnedAssetIDs); err != nil {
		return err
	}
	if err = assets.DeleteOwnedRecords(ctx, p.DB, p.Job.UserID, ids); err != nil {
		return err
	}
	if err = p.Mark(ctx, "memberships"); err != nil {
		return err
	}
	if err = events.PurgeMember(ctx, p.DB, p.Job.UserID); err != nil {
		return err
	}
	if err = p.Mark(ctx, "asset-requests"); err != nil {
		return err
	}
	if err = assets.PurgeRequests(ctx, p.DB, p.Job.UserID); err != nil {
		return err
	}
	if err = p.Mark(ctx, "activity-resources"); err != nil {
		return err
	}
	if err = events.PurgeActivityResources(ctx, p); err != nil {
		return err
	}
	if err = p.Mark(ctx, "idea-posts"); err != nil {
		return err
	}
	return content.PurgeIdeaPosts(ctx, p)
}

func (owner ProductPurge) References(ctx context.Context, p *accounts.PurgeContext) error {
	db, user := p.DB, p.Job.UserID
	remove := func(collection string, fields ...string) error {
		return store.DeleteByAnyField(ctx, db, collection, user, fields...)
	}
	if err := remove("contactAccessOperations", "actor", "target"); err != nil {
		return err
	}
	if err := affinity.PurgeRatings(ctx, db, user); err != nil {
		return err
	}
	for _, name := range []string{"userAffinityEdges", "userFriendships"} {
		if err := remove(name, "leftUserId", "rightUserId"); err != nil {
			return err
		}
	}
	if err := remove("userExperienceProfiles", "userId"); err != nil {
		return err
	}
	if err := remove("userFilterPreferences", "userId", "createdUser", "updatedUser"); err != nil {
		return err
	}
	if err := remove("userPageFilterPreferences", "userId"); err != nil {
		return err
	}
	if err := p.PurgeAccess(ctx, owner); err != nil {
		return err
	}
	if err := remove("userFeedback", "userId", "createdUser", "updatedUser"); err != nil {
		return err
	}
	if err := remove("userReports", "userId", "targetUserId", "createdUser", "updatedUser"); err != nil {
		return err
	}
	if err := p.DeleteSessionActions(ctx); err != nil {
		return err
	}
	if err := remove("photoFeedViews", "userId"); err != nil {
		return err
	}
	if err := remove("payments", "userId"); err != nil {
		return err
	}
	if err := email.PurgeDeliveryData(ctx, db, user); err != nil {
		return err
	}
	if err := p.PurgeNotificationDelivery(ctx); err != nil {
		return err
	}
	if err := store.Anonymize(ctx, db, "eventTicketAudit", user, "holderUserId", "actorUserId", "originalUsedByUserId"); err != nil {
		return err
	}
	if err := remove("shareTokens", "ownerUserId"); err != nil {
		return err
	}
	if err := remove("feedbackAnswers", "viewerUserId", "targetUserId", "createdUser", "updatedUser"); err != nil {
		return err
	}
	if err := remove("feedbackStates", "viewerUserId", "createdUser", "updatedUser"); err != nil {
		return err
	}
	if err := remove("affinityRecomputeTasks", "targetId", "createdUser", "updatedUser"); err != nil {
		return err
	}
	if err := store.DeleteByAnyField(ctx, db, "affinityRecomputeTasks", "USER:"+user, "targetId"); err != nil {
		return err
	}
	if err := remove("eventLeaderboardEntries", "memberId", "homeMemberId", "awayMemberId", "createdUser", "updatedUser"); err != nil {
		return err
	}
	if err := p.AnonymizeHelpAuthors(ctx); err != nil {
		return err
	}
	if err := store.Anonymize(ctx, db, "schedulerPlanMarkers", user, "updatedUser"); err != nil {
		return err
	}
	if err := email.AnonymizeAuthors(ctx, db, user); err != nil {
		return err
	}
	if err := p.AnonymizeNotificationAuthors(ctx); err != nil {
		return err
	}
	return store.Anonymize(ctx, db, "affinityConfigs", user, "changedUser")
}

func (ProductPurge) Unlink(ctx context.Context, p *accounts.PurgeContext) error {
	return operator.PreparePurgeUnlink(ctx, p.DB, p.Job.UserID, p.Storage.Demo)
}
