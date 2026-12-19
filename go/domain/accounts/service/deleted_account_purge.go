package service

import (
	"context"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	affinityapi "github.com/fssrepository/myscoutee-server/go/domain/affinity/transport"
	assetsapi "github.com/fssrepository/myscoutee-server/go/domain/assets/transport"
	contentapi "github.com/fssrepository/myscoutee-server/go/domain/content/transport"
	emailapi "github.com/fssrepository/myscoutee-server/go/domain/email/transport"
	eventsapi "github.com/fssrepository/myscoutee-server/go/domain/events/transport"
	feedback "github.com/fssrepository/myscoutee-server/go/domain/feedback/service"
	operatorapi "github.com/fssrepository/myscoutee-server/go/domain/operator/transport"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	paymentsapi "github.com/fssrepository/myscoutee-server/go/domain/payments/transport"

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
	clients map[support.Binding]*support.Client
}

func RemoteProductPurge() (ProductPurge, error) {
	remote := ProductPurge{clients: map[support.Binding]*support.Client{}}
	for _, binding := range []support.Binding{assetsapi.Ownership, affinityapi.Privacy, contentapi.Privacy, paymentsapi.Privacy, emailapi.Privacy, eventsapi.Privacy, assetsapi.Privacy, operatorapi.Privacy} {
		client, err := binding.Client()
		if err != nil {
			return ProductPurge{}, err
		}
		remote.clients[binding] = client
	}
	return remote, nil
}

func (owner ProductPurge) run(ctx context.Context, p *accounts.PurgeContext, action support.PrivacyAction, local support.Cleanup) error {
	if owner.clients == nil {
		return local(ctx, p.DB, p.Job.UserID)
	}
	client := owner.clients[action.Binding]
	if client == nil {
		return support.ErrInvalid
	}
	return action.Run(ctx, client.For(p.Storage.Demo), p.Group, p.Job.UserID)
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

func (owner ProductPurge) BeforeChat(ctx context.Context, p *accounts.PurgeContext) error {
	if err := p.Mark(ctx, "owned-events"); err != nil {
		return err
	}
	if owner.clients != nil {
		if err := owner.purgeOwned(ctx, p); err != nil {
			return err
		}
	} else {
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
	}
	if err := p.Mark(ctx, "memberships"); err != nil {
		return err
	}
	if err := owner.run(ctx, p, eventsapi.PurgeActivityMemberships, events.PurgeMember); err != nil {
		return err
	}
	if err := owner.run(ctx, p, eventsapi.PurgeManagedEventAdminReferences, events.PurgeManagedAdmins); err != nil {
		return err
	}
	if err := p.Mark(ctx, "asset-requests"); err != nil {
		return err
	}
	if err := owner.run(ctx, p, assetsapi.PurgeRemainingAssetRequests, assets.PurgeRequests); err != nil {
		return err
	}
	if err := p.Mark(ctx, "activity-resources"); err != nil {
		return err
	}
	if owner.clients != nil {
		if err := owner.purgeResources(ctx, p); err != nil {
			return err
		}
	} else if err := events.PurgeActivityResources(ctx, p.DB, p.Job.UserID, p.Job.OwnedEventIDs, p.Job.OwnedAssetIDs); err != nil {
		return err
	}
	if err := p.Mark(ctx, "idea-posts"); err != nil {
		return err
	}
	if err := owner.run(ctx, p, contentapi.PurgeIdeaPosts, func(ctx context.Context, db *mongo.Database, user string) error {
		return content.PurgeIdeaPosts(ctx, db, user, p.Storage)
	}); err != nil {
		return err
	}
	return nil
}

func (owner ProductPurge) References(ctx context.Context, p *accounts.PurgeContext) error {
	db, user := p.DB, p.Job.UserID
	remove := func(collection string, fields ...string) error {
		return store.DeleteByAnyField(ctx, db, collection, user, fields...)
	}
	if err := remove("contactAccessOperations", "actor", "target"); err != nil {
		return err
	}
	if err := owner.run(ctx, p, affinityapi.PurgeRatings, affinity.PurgeRatings); err != nil {
		return err
	}
	if err := owner.run(ctx, p, affinityapi.PurgeEdges, affinity.PurgeEdges); err != nil {
		return err
	}
	if err := remove("userFriendships", "leftUserId", "rightUserId"); err != nil {
		return err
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
	if err := owner.run(ctx, p, contentapi.PurgeFeedback, content.PurgeFeedback); err != nil {
		return err
	}
	if err := owner.run(ctx, p, contentapi.PurgeReports, content.PurgeReports); err != nil {
		return err
	}
	if err := p.DeleteSessionActions(ctx); err != nil {
		return err
	}
	if err := owner.run(ctx, p, contentapi.PurgeFeedViews, content.PurgeFeedViews); err != nil {
		return err
	}
	if err := owner.run(ctx, p, paymentsapi.PurgePayerRecords, payments.PurgePayerRecords); err != nil {
		return err
	}
	if err := owner.run(ctx, p, emailapi.PurgeDeliveryData, email.PurgeDeliveryData); err != nil {
		return err
	}
	if err := p.PurgeNotificationDelivery(ctx); err != nil {
		return err
	}
	if err := owner.run(ctx, p, eventsapi.AnonymizeTicketAudit, events.AnonymizeTicketAudit); err != nil {
		return err
	}
	if err := owner.run(ctx, p, contentapi.PurgeShareTokens, content.PurgeShareTokens); err != nil {
		return err
	}
	if err := owner.run(ctx, p, eventsapi.PurgeFeedback, feedback.PurgeFeedback); err != nil {
		return err
	}
	if err := owner.run(ctx, p, affinityapi.PurgeTasks, affinity.PurgeTasks); err != nil {
		return err
	}
	if err := owner.run(ctx, p, eventsapi.PurgeLeaderboard, events.PurgeLeaderboard); err != nil {
		return err
	}
	if err := p.AnonymizeHelpAuthors(ctx); err != nil {
		return err
	}
	if err := owner.run(ctx, p, eventsapi.AnonymizeSchedulerMarkers, events.AnonymizeSchedulerMarkers); err != nil {
		return err
	}
	if err := owner.run(ctx, p, emailapi.AnonymizeAuthors, email.AnonymizeAuthors); err != nil {
		return err
	}
	if err := p.AnonymizeNotificationAuthors(ctx); err != nil {
		return err
	}
	if err := owner.run(ctx, p, affinityapi.AnonymizeAuthors, affinity.AnonymizeAuthors); err != nil {
		return err
	}
	return nil
}
func (owner ProductPurge) Unlink(ctx context.Context, p *accounts.PurgeContext) error {
	if err := owner.run(ctx, p, operatorapi.PreparePurgeUnlink, func(ctx context.Context, db *mongo.Database, user string) error {
		return operator.PreparePurgeUnlink(ctx, db, user, p.Storage.Demo)
	}); err != nil {
		return err
	}
	return nil
}
