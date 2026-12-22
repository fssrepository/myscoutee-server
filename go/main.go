package main

import (
	"context"
	"errors"
	chatconfig "github.com/fssrepository/myscoutee-server/go/domain/chat/config"
	helpconfig "github.com/fssrepository/myscoutee-server/go/domain/help/config"
	registryconfig "github.com/fssrepository/myscoutee-server/go/domain/registry/config"
	"log"
	"net/http"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	accountservice "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/config"
	devices "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	chats "github.com/fssrepository/myscoutee-base/server/go/domain/chat/service"
	email "github.com/fssrepository/myscoutee-base/server/go/domain/email/controller"
	help "github.com/fssrepository/myscoutee-base/server/go/domain/help/controller"
	integrations "github.com/fssrepository/myscoutee-base/server/go/domain/integrations/controller"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/controller"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/controller"
	storage "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
	indexes "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/config"
	notifications "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/controller"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	platform "github.com/fssrepository/myscoutee-base/server/go/domain/platform/controller"
	"github.com/fssrepository/myscoutee-server/go/common/config"
	projections "github.com/fssrepository/myscoutee-server/go/common/config/mongo"
	"github.com/fssrepository/myscoutee-server/go/common/delivery"
	"github.com/fssrepository/myscoutee-server/go/common/delivery/lifecycle"
	access "github.com/fssrepository/myscoutee-server/go/domain/access/security"
	profileapi "github.com/fssrepository/myscoutee-server/go/domain/accounts/controller"
	contacts "github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	profile "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	adminapi "github.com/fssrepository/myscoutee-server/go/domain/administration/controller"
	adminservice "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
	rates "github.com/fssrepository/myscoutee-server/go/domain/affinity/controller"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	assets "github.com/fssrepository/myscoutee-server/go/domain/assets/controller"
	campaignconfig "github.com/fssrepository/myscoutee-server/go/domain/campaigns/config"
	campaignsapi "github.com/fssrepository/myscoutee-server/go/domain/campaigns/controller"
	campaigns "github.com/fssrepository/myscoutee-server/go/domain/campaigns/service"
	chatcontroller "github.com/fssrepository/myscoutee-server/go/domain/chat/controller"
	chataccess "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
	communityconfig "github.com/fssrepository/myscoutee-server/go/domain/community/config"
	communityapi "github.com/fssrepository/myscoutee-server/go/domain/community/controller"
	communityCounters "github.com/fssrepository/myscoutee-server/go/domain/community/service"
	contentconfig "github.com/fssrepository/myscoutee-server/go/domain/content/config"
	content "github.com/fssrepository/myscoutee-server/go/domain/content/controller"
	scheduled "github.com/fssrepository/myscoutee-server/go/domain/email/service"
	eventsapi "github.com/fssrepository/myscoutee-server/go/domain/events/controller"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	feedbackapi "github.com/fssrepository/myscoutee-server/go/domain/feedback/controller"
	feedback "github.com/fssrepository/myscoutee-server/go/domain/feedback/service"
	groupapi "github.com/fssrepository/myscoutee-server/go/domain/groups/controller"
	community "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
	integrationController "github.com/fssrepository/myscoutee-server/go/domain/integrations/controller"
	integrationService "github.com/fssrepository/myscoutee-server/go/domain/integrations/service"
	mediadeletion "github.com/fssrepository/myscoutee-server/go/domain/media/service"
	adminsocket "github.com/fssrepository/myscoutee-server/go/domain/notifications/websocket"
	operator "github.com/fssrepository/myscoutee-server/go/domain/operator/controller"
	operatorservice "github.com/fssrepository/myscoutee-server/go/domain/operator/service"
	paymentconfig "github.com/fssrepository/myscoutee-server/go/domain/payments/config"
	paymentapi "github.com/fssrepository/myscoutee-server/go/domain/payments/controller"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	platformjobs "github.com/fssrepository/myscoutee-server/go/domain/platform/service"
)

func initializeDatabase(ctx context.Context, _ *http.ServeMux, db bootstrap.Databases) error {
	return db.Across(func(database *mongo.Database) error {
		if err := communityconfig.EnsureIndexes(ctx, database); err != nil {
			return err
		}
		if err := campaignconfig.EnsureIndexes(ctx, database); err != nil {
			return err
		}
		if err := indexes.EnsureGrouped(ctx, database, "notificationTemplates", "templateKey", "notification_template_key_group", "notification_template_key"); err != nil {
			return err
		}
		if err := indexes.EnsureRules(ctx, database); err != nil {
			return err
		}
		if err := scheduled.EnsureMessageIndexes(ctx, database); err != nil {
			return err
		}
		if err := feedback.EnsureFeedbackIndexes(ctx, database); err != nil {
			return err
		}
		if err := paymentconfig.EnsureBasketIndexes(ctx, database); err != nil {
			return err
		}
		if err := contacts.EnsureContactIndexes(ctx, database); err != nil {
			return err
		}
		if err := events.EnsureMingleIndexes(ctx, database); err != nil {
			return err
		}
		if err := events.EnsureWatchIndexes(ctx, database); err != nil {
			return err
		}
		if err := events.EnsurePlanIndex(ctx, database); err != nil {
			return err
		}
		if err := lifecycle.EnsureIndex(ctx, database.Collection("assets")); err != nil {
			return err
		}
		if err := events.EnsureLifecycleIndex(ctx, database); err != nil {
			return err
		}
		if err := events.EnsureTicketIndexes(ctx, database); err != nil {
			return err
		}
		if err := contentconfig.EnsureIndexes(ctx, database); err != nil {
			return err
		}
		if err := adminservice.EnsureTelemetryIndexes(ctx, database); err != nil {
			return err
		}
		if err := affinity.EnsureGraphIndexes(ctx, database); err != nil {
			return err
		}
		if err := affinity.EnsureRecomputeIndexes(ctx, database); err != nil {
			return err
		}
		if err := operatorservice.EnsureRegistryIndexes(ctx, database); err != nil {
			return err
		}
		if err := integrationService.EnsureInviteIndexes(ctx, database); err != nil {
			return err
		}
		if err := integrationService.EnsureWebhookIndexes(ctx, database); err != nil {
			return err
		}
		if err := chat.EnsureMediaIndexes(ctx, database); err != nil {
			return err
		}
		return affinity.InitializeRatings(ctx, database)
	})
}

func accountRoutes(ctx context.Context, mux *http.ServeMux, db bootstrap.Databases) error {
	labels, err := localization.RegisterWithCaches(ctx, mux, db)
	if err != nil {
		return err
	}
	auth, err := accounts.NewAuth(ctx, db, labels)
	if err != nil {
		return err
	}
	email.Register(mux, auth, db, labels)
	operator.RegisterRegistry(mux, auth, labels)
	operatorservice.OperatorRegistry{DB: db.Real, Config: registryconfig.Load(false), Labels: labels[db.Real], Accept: "en"}.StartReports(ctx)
	operatorservice.StartIdentityJobs(ctx, db.Real, db.Demo)
	platform.RegisterConfiguration(mux, auth, payments.AvailableProviders, payments.ValidExchangeSource)
	platform.RegisterTLS(mux, auth, "/var/lib/myscoutee/tls")
	auth.Notifications = jobs.Routing{Parameters: config.NotificationParameters, Workspaces: community.NotificationWorkspaces}
	devices.RegisterDevices(mux, auth)
	chatState := devices.RegisterChats(ctx, mux, auth, db.Redis, chatconfig.Presentation())
	store := media.Register(mux, auth, chatState, access.ResourceMedia)
	integrationAPI := integrations.Config{Product: func(bind integrations.Bind) {
		integrationController.Register(bind, db.Redis, store)
		integrationController.RegisterDomain(bind, chatState)
	}, Webhook: &integrations.Watch{Configure: integrationService.ConfigureWatch, Send: integrationService.SendWatch}, EventOwnership: integrationService.EventOwnership, Capabilities: integrationService.GroupCapabilities, AdminStatistics: integrationService.AdminStatistics, Summaries: integrationService.AccountSummaries, Workspace: integrationService.MCPWorkspace, DisableWebhooks: integrationService.DisableTokenWebhooks}
	integrationAPI.Register(mux, auth, chatState)
	chatcontroller.RegisterChats(mux, auth, chatState)
	chatcontroller.RegisterResourceConversations(mux, auth, chatState)
	chatcontroller.RegisterSupport(mux, auth, chatState)
	observer := &accountservice.StatusObserver{Changed: affinity.AdminStatusChanged, Support: func(ctx context.Context, store *mongo.Database, demo bool, user, message bson.M) error {
		_, status := chataccess.SendAdminSupportMessage(ctx, chatState.Chats(store, demo, auth.FirebaseEnabled(), user), user, message, "blocked")
		if status != 200 {
			return errors.New("profile support delivery pending")
		}
		return nil
	}}
	registries := jobs.ScheduledJobs(db, true)
	for _, registry := range registries {
		affinity.StartGraphLayout(ctx, registry, labels[registry.DB])
		adminservice.WatchTelemetry(ctx, db.Changes[registry.DB], registry, labels[registry.DB])
		events.WatchMembershipCounters(db.Changes[registry.DB], registry.DB)
		communityCounters.WatchCommunityCounters(db.Changes[registry.DB], registry.DB)
		campaigns.WatchCounters(db.Changes[registry.DB], registry.DB)
		feedback.WatchFeedbackCounters(db.Changes[registry.DB], registry.DB)
		feedback.WatchEvaluationCounters(db.Changes[registry.DB], registry.DB)
		outbox := jobs.Outbox{DB: registry.DB, Demo: registry.Demo, Firebase: auth.FirebaseEnabled(), Routing: auth.Notifications}
		eventWork := eventsapi.LifecycleWork()
		eventWork.Outbox = &outbox
		eventWork.Recovery().Watch(db.Changes[registry.DB], registry.DB)
		assets.LifecycleWork(outbox).Recovery().Watch(db.Changes[registry.DB], registry.DB)
		communityCounters.WatchVoting(db.Changes[registry.DB], registry, outbox)
		affinity.RecomputeWorker{ModelStatus: platformjobs.ModelStatus{Outbox: outbox}}.Start(ctx, db.Changes[registry.DB], registry, labels[registry.DB])
		payments.WatchCancellations(db.Changes[registry.DB], registry, outbox, db.Real == db.Demo, func(ctx context.Context, box jobs.Outbox, profile bson.M, id, uid string) int {
			_, code := eventsapi.ApplyEventRemoval(ctx, box, db.Redis, chatState, profile, id, uid, payments.LocalPayments{})
			return code
		})
		payments.WatchExchangeRates(db.Changes[registry.DB], registry, outbox)
		payments.WatchCardExpiry(db.Changes[registry.DB], registry, outbox)
		payments.WatchBasketExpiry(db.Changes[registry.DB], registry, auth.Notifications, payments.MembershipExpiry(profile.RefreshEventCounters, payments.LoadBasket))
		scheduler := eventsapi.Scheduler()
		scheduler.WatchInvitations(db.Changes[registry.DB], registry, outbox)
		integrationService.WatchResourceChanges(ctx, db.Changes[registry.DB], registry.DB)
		integrationService.WatchEncounters(db.Changes[registry.DB], registry, outbox.Routing)
		profile.WatchContactAccess(db.Changes[registry.DB], outbox)
		scheduler.WatchMingle(db.Changes[registry.DB], registry, outbox)
		scheduler.WatchGroups(db.Changes[registry.DB], registry, outbox, eventsapi.RoomChat(chatState.Chats(registry.DB, registry.Demo, auth.FirebaseEnabled(), nil)))
		events.WatchAvailability(db.Changes[registry.DB], registry, outbox, profile.RefreshEventCounters)
		content.Review(registry.DB, registry.Demo, auth.FirebaseEnabled(), chatState).Watch(db.Changes[registry.DB], registry)
		scheduled.WatchDeliveries(db.Changes[registry.DB], registry, labels[registry.DB])
		messages := scheduled.MessageWorker{Labels: labels[registry.DB], Inactivate: profile.AccountInactivity(observer), Audience: events.NotificationAudience}
		messages.Watch(db.Changes[registry.DB], registry, outbox)
		messages.WatchCampaigns(ctx, db.Changes[registry.DB], registry, outbox)
		communityCounters.WatchScheduledCases(db.Changes[registry.DB], registry, outbox, func(ctx context.Context, item *communityCounters.CaseConversation) error {
			return chataccess.SyncCaseChat(ctx, chatState.Chats(registry.DB, registry.Demo, auth.FirebaseEnabled(), nil), item.ID, item)
		})
	}
	adminsocket.Register(ctx, mux, auth, registries)
	notifications.StartDelivery(db, registries, auth, chatState.Connected)
	retries, err := delivery.NewWorker(ctx)
	if err != nil {
		return err
	}
	for _, worker := range integrationAPI.WebhookWorkers(auth, registries) {
		if err := integrationService.RegisterWebhookRetries(retries, db.Changes[worker.Registry.DB], worker); err != nil {
			return err
		}
	}
	if err := projections.StartProjectionSignals(ctx, db, registries, retries); err != nil {
		return err
	}
	deletions, err := storage.StartDeletionWorkers(ctx, registries, store, true)
	if err != nil {
		return err
	}
	adminapi.RegisterNotifications(ctx, mux, auth, registries, deletions, chatState, labels)
	for _, worker := range deletions {
		communityCounters.WatchDocumentDeletion(db.Changes[worker.DB], worker.MediaDeletionProcessor)
		if err := mediadeletion.RegisterRetries(retries, db.Changes[worker.DB], worker); err != nil {
			return err
		}
	}
	purge := accountservice.DeletedAccountPurge{Store: store, Product: profile.ProductPurge{}, Chat: chats.PurgeUserChatActivity}
	purge.Start(ctx, registries)
	accountservice.DeletedAccountWarning{Purge: purge, Labels: labels}.Start(ctx, registries)
	help.RegisterConsents(mux, auth)
	if err := platform.RegisterUpdates(ctx, mux, auth, "myscoutee"); err != nil {
		return err
	}
	notifications.Register(mux, auth, true)
	auth.Workspace = profile.Select
	auth.Register(mux, profile.Read)
	auth.RegisterProfileWrites(mux, profile.ProfileWriter{})
	auth.RegisterLifecycle(mux, observer)
	profileapi.Register(mux, auth)
	profileapi.RegisterModeration(mux, auth, db.Redis)
	adminapi.RegisterIdeas(mux, auth, documents, store, db.Redis)
	adminapi.RegisterHelp(mux, auth, documents, db.Redis)
	adminapi.RegisterAffinityGraph(mux, auth)
	adminapi.RegisterStats(mux, auth, labels)
	adminapi.RegisterParams(mux, auth, labels, db.Redis)
	adminapi.RegisterModeration(mux, auth, chatState, observer, db.Redis)
	assets.Register(mux, auth, db.Redis)
	communityapi.Register(mux, auth, chatState)
	campaignsapi.Register(mux, auth)
	rates.Register(mux, auth, db.Redis)
	feedbackapi.Register(mux, auth, db.Redis)
	groupapi.Register(mux, auth, db.Redis)
	paymentapi.Register(mux, auth, labels)
	paymentapi.RegisterMethods(mux, auth, db.Demo)
	paymentapi.RegisterEventCheckout(mux, auth, chatState)
	eventsapi.RegisterEvents(mux, auth, db.Redis, chatState, payments.LocalPayments{})
	eventsapi.RegisterMembers(mux, auth, db.Redis, chatState, payments.LocalPayments{})
	integrationController.RegisterParticipantInvites(mux, auth, db.Redis)
	content.RegisterShareTokens(mux, auth)
	content.RegisterPhotoFeed(mux, auth)
	content.RegisterContentModeration(mux, auth, chatState)
	return content.Landing{Documents: documents, Labels: labels}.Register(ctx, mux, db)
}

var documents = helpconfig.Documents()

func main() {
	profiles := accounts.Config{Memberships: community.Memberships}
	if err := bootstrap.Run("1", initializeDatabase, accountRoutes, documents.Register, platform.Config{DemoProvider: payments.DemoProvider}.Register, profiles.Register); err != nil {
		log.Fatal(err)
	}
}
