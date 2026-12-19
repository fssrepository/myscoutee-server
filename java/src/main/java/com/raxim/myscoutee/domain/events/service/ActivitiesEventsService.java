package com.raxim.myscoutee.domain.events.service;

import com.raxim.myscoutee.domain.events.mapper.ActivityEventSubEventsMapper.SubEventDefinitionTimelineEntry;
import static com.raxim.myscoutee.domain.events.mapper.ActivityEventMapper.safeText;
import static com.raxim.myscoutee.domain.events.mapper.ActivityEventMapper.normalizeId;
import static com.raxim.myscoutee.domain.events.mapper.ActivityEventMapper.safeDouble;
import static com.raxim.myscoutee.domain.events.mapper.ActivityEventMapper.nullableCount;
import static com.raxim.myscoutee.domain.events.mapper.ActivityEventMapper.normalizeCount;
import com.raxim.myscoutee.domain.groups.api.GroupDirectory;

import com.raxim.myscoutee.domain.groups.api.WorkspaceContext;

import com.raxim.myscoutee.domain.accounts.api.CurrentProfile;

import com.raxim.myscoutee.domain.accounts.api.ActivityCounters;
import com.raxim.myscoutee.domain.administration.api.OperationalTelemetry;
import com.raxim.myscoutee.domain.affinity.api.EventAffinityScores;
import com.raxim.myscoutee.domain.affinity.api.AffinityStatusChanges;
import com.raxim.myscoutee.domain.campaigns.api.Campaigns;
import com.raxim.myscoutee.domain.chat.api.AttachmentLifecycle;
import com.raxim.myscoutee.domain.chat.api.EventConversations;
import com.raxim.myscoutee.domain.content.api.ContentRegistration;
import com.raxim.myscoutee.domain.email.api.ScheduledMessages;
import com.raxim.myscoutee.domain.payments.api.CheckoutBaskets;
import com.raxim.myscoutee.domain.payments.api.CheckoutPricing;
import com.raxim.myscoutee.domain.payments.api.EventPayments;
import java.util.Map;
import static com.raxim.myscoutee.domain.media.dto.MediaDtos.normalizeImageDetails;

import java.text.Normalizer;
import java.time.Instant;
import java.time.LocalDate;
import java.time.LocalDateTime;
import java.time.ZoneOffset;
import java.time.format.DateTimeParseException;
import java.time.temporal.ChronoUnit;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Comparator;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;
import java.util.function.Supplier;
import java.util.regex.Pattern;

import org.bson.Document;
import org.bson.types.ObjectId;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;
import org.springframework.beans.factory.ObjectProvider;
import org.springframework.beans.BeanUtils;
import org.springframework.data.domain.Sort;
import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.data.mongodb.core.geo.GeoJsonPoint;
import org.springframework.data.mongodb.core.query.Criteria;
import org.springframework.data.mongodb.core.query.Query;
import org.springframework.stereotype.Service;
import org.springframework.http.HttpStatus;
import org.springframework.web.server.ResponseStatusException;
import com.raxim.myscoutee.domain.accounts.api.FriendshipReads;
import org.springframework.util.StringUtils;

import tools.jackson.core.type.TypeReference;
import tools.jackson.databind.ObjectMapper;

import com.raxim.myscoutee.domain.events.document.ActivityEvent;
import com.raxim.myscoutee.domain.events.document.ActivityMainEventRuntime;
import com.raxim.myscoutee.domain.events.document.ActivityMember;
import com.raxim.myscoutee.domain.events.document.ActivityMingleSession;
import com.raxim.myscoutee.domain.events.document.ActivitySubEventGroup;
import com.raxim.myscoutee.domain.events.document.ActivitySubEventResource;
import com.raxim.myscoutee.domain.events.document.ActivitySubEventStageRuntime;
import com.raxim.myscoutee.domain.events.document.EventWatchSubscription;
import com.raxim.myscoutee.domain.affinity.api.EdgeView;
import com.raxim.myscoutee.domain.accounts.api.DiscoveryProfile;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventDetailDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventInvitationContextDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventActionRequestDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventCheckoutBasketDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventCheckoutBasketItemDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventCheckoutAssetSelectionDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventCheckoutOptionalSubEventDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventCheckoutPricingSummaryRowDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventCheckoutRequestDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventCheckoutSessionDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventCheckoutSlotDayDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventCheckoutSlotDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventCheckoutSlotsQueryDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventCheckoutSlotsResultDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventCheckoutStateChangeRequestDto;
import com.raxim.myscoutee.domain.payments.api.PaymentView;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventParticipationActionResultDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventListPageDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventStageActionRequestDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventStageActionResultDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventSubEventsQueryDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventSubEventsResultDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventSubEventsSlotPage;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventSubEventsSlotDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.UserActivityCounterDeltaDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.UserChatCounterDeltaDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.UserEventCounterDeltaDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventsExplorePageDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventsExploreQueryDto;
import com.raxim.myscoutee.domain.events.dto.EventsDtos.EventsFilterRequestDto;
import com.raxim.myscoutee.domain.events.dto.EventLeaderboardDtos.EventLeaderboardFifaStandingRowDto;
import com.raxim.myscoutee.domain.events.dto.EventLeaderboardDtos.EventLeaderboardGroupDto;
import com.raxim.myscoutee.domain.events.dto.EventLeaderboardDtos.EventLeaderboardMemberDto;
import com.raxim.myscoutee.domain.events.dto.EventLeaderboardDtos.EventLeaderboardScoreStandingRowDto;
import com.raxim.myscoutee.domain.events.dto.EventLeaderboardDtos.EventLeaderboardStateDto;
import com.raxim.myscoutee.common.dto.SharedDtos.EventSlotOccurrenceDto;
import com.raxim.myscoutee.common.dto.SharedDtos.EventSlotTemplateDto;
import com.raxim.myscoutee.common.dto.SharedDtos.ActivitySubEventResourceStateDto;
import com.raxim.myscoutee.common.dto.SharedDtos.ActivitySubEventStageRuntimeStateDto;
import com.raxim.myscoutee.common.dto.SharedDtos.LocationCoordinatesDto;
import com.raxim.myscoutee.common.dto.SharedDtos.MingleConfigurationDto;
import com.raxim.myscoutee.common.dto.SharedDtos.PolicyItemDto;
import com.raxim.myscoutee.common.dto.SharedDtos.PricingActionDto;
import com.raxim.myscoutee.common.dto.SharedDtos.PricingConfigDto;
import com.raxim.myscoutee.common.dto.SharedDtos.PricingDemandRuleDto;
import com.raxim.myscoutee.common.dto.SharedDtos.PricingTimeRuleDto;
import com.raxim.myscoutee.common.dto.SharedDtos.SubEventItemDto;
import com.raxim.myscoutee.common.dto.SharedDtos.SubEventDefinitionDto;
import com.raxim.myscoutee.domain.events.document.SubEventItem;
import com.raxim.myscoutee.domain.events.repository.ActivityMembersRepository;
import com.raxim.myscoutee.domain.events.repository.ActivityEventsRepository;
import com.raxim.myscoutee.domain.events.repository.ActivityMingleSessionsRepository;
import com.raxim.myscoutee.domain.events.repository.ActivitySubEventGroupsRepository;
import com.raxim.myscoutee.domain.events.repository.ActivitySubEventResourcesRepository;
import com.raxim.myscoutee.domain.events.repository.ActivitySubEventStageRuntimeRepository;
import com.raxim.myscoutee.domain.affinity.api.EdgeDirectory;
import com.raxim.myscoutee.domain.accounts.api.DiscoveryProfiles;
import com.raxim.myscoutee.domain.events.repository.EventWatchSubscriptionsRepository;
import com.raxim.myscoutee.domain.access.api.AccessPermissions;
import com.raxim.myscoutee.domain.events.mapper.ActivityEventDetailMapper;
import com.raxim.myscoutee.domain.events.mapper.ActivityEventMapper;
import com.raxim.myscoutee.domain.events.mapper.ActivityEventSubEventsMapper;
import com.raxim.myscoutee.domain.events.mapper.ActivityEventSubEventsMapper.SubEventResourceLookup;
import com.raxim.myscoutee.domain.events.mapper.ActivityEventSubEventsMapper.SubEventStageRuntimeLookup;
import com.raxim.myscoutee.domain.events.mapper.ActivityEventSubEventsMapper.SubEventStateLookups;
import com.raxim.myscoutee.domain.events.mapper.ActivitySubEventResourceMapper;
import com.raxim.myscoutee.domain.events.mapper.ActivitySubEventStageRuntimeMapper;
import com.raxim.myscoutee.domain.events.mapper.SubEventItemMapper;
import com.raxim.myscoutee.domain.notifications.api.NotificationDelivery;
import com.raxim.myscoutee.domain.notifications.api.NotificationDelivery.NotificationIntent;

@Service
public class ActivitiesEventsService implements com.raxim.myscoutee.domain.events.api.EventCheckout, com.raxim.myscoutee.domain.events.api.FeedEvents, com.raxim.myscoutee.domain.events.api.EventOperations {
    private final EventLifecycleWork lifecycleWork;
    private final com.raxim.myscoutee.domain.chat.api.ChatDirectory lifecycleChats;
    private record LifecyclePlan(boolean available, String attachmentReason, String notificationReason, List<String> audience) {}

    private LifecyclePlan lifecyclePlan(String sourceId, String actor, boolean available, String attachmentReason,
            String notificationReason, boolean acceptedOnly, ActivitiesMembersService.OwnerMembersSnapshot snapshot) {
        var audience = new LinkedHashSet<String>();
        if (notificationReason != null && snapshot != null) {
            audience.addAll(snapshot.acceptedMemberUserIds());
            if (!acceptedOnly) {
                audience.addAll(snapshot.pendingMemberUserIds()); audience.addAll(snapshot.invitedMemberUserIds());
                audience.addAll(snapshot.pendingRequestMemberUserIds());
            }
        }
        if (notificationReason != null && !acceptedOnly) audience.addAll(activeSubEventResourceAudienceUserIds(sourceId));
        audience.removeIf(id -> id == null || id.isBlank() || id.equals(actor));
        return new LifecyclePlan(available, attachmentReason, notificationReason, List.copyOf(audience));
    }

    private final com.raxim.myscoutee.domain.accounts.api.FollowingEvents followingEvents;
    private final GroupDirectory groupDirectory;
    private static final ObjectMapper OBJECT_MAPPER = new ObjectMapper();
    private static final Logger LOGGER = LoggerFactory.getLogger(ActivitiesEventsService.class);
    private static final String OWNER_TYPE_EVENT = "event";
    private static final String OWNER_TYPE_SUB_EVENT = "subEvent";
    private static final String OWNER_TYPE_GROUP = "group";
    private static final String MEMBER_STATUS_ACCEPTED = "accepted";
    private static final String MEMBER_STATUS_PENDING = "pending";
    private static final String MEMBER_STATUS_INVITED = "I";
    private static final String MEMBER_STATUS_DELETED = "deleted";
    private static final String STAGE_STATUS_ACTIVE = "A";
    private static final String STAGE_STATUS_START_REVIEW = "RS";
    private static final String STAGE_STATUS_SCORE_REVIEW = "SR";
    private static final String STAGE_STATUS_FINALIZED = "F";
    private static final String STAGE_STATUS_SUSPENDED = "S";
    private static final String STAGE_STATUS_ERROR = "E";
    private static final String STAGE_ACTION_START = "start-tournament";
    private static final String STAGE_ACTION_CLOSE = "close-stage";
    private static final String STAGE_ACTION_FINALIZE = "finalize-stage";
    private static final String STAGE_ACTION_REOPEN = "reopen-scores";
    private static final String STAGE_ACTION_SUSPEND = "suspend-tournament";
    private static final String STAGE_ACTION_RESUME = "resume-tournament";
    private static final String TOURNAMENT_SYSTEM_USER_ID = "scheduler";
    private static final String TOURNAMENT_SYSTEM_NAME = "MyScoutee System";
    private static final String MAIN_EVENT_RUNTIME_KIND = ActivityMainEventRuntime.RUNTIME_KIND_MAIN_EVENT;
    private static final String RUNTIME_STATUS_DELETED = "D";
    private static final int MONGO_NO_QUERY_EXECUTION_PLANS_CODE = 291;
    private static final double AFFINITY_DISTANCE_BOOST_SCALE = 10_000d;
    private static final AtomicBoolean MISSING_EVENT_GEO_INDEX_WARNING_LOGGED = new AtomicBoolean(false);
    private static final ThreadLocal<EventQueryContext> ACTIVE_CONTEXT = new ThreadLocal<>();

    private final ContentRegistration contentModeration;

    private final Campaigns campaigns;
    private final ActivityEventsRepository activityEventsRepository;
    private final ActivitySubEventGroupsRepository activitySubEventGroupsRepository;
    private final ActivitySubEventResourcesRepository activitySubEventResourcesRepository;
    private final ActivitySubEventStageRuntimeRepository activitySubEventStageRuntimeRepository;
    private final ActivityMembersRepository activityMembersRepository;
    private final ActivityMingleSessionsRepository activityMingleSessionsRepository;
    private final DiscoveryProfiles usersRepository;
    private final FriendshipReads friendshipFacts;
    private final EdgeDirectory userAffinityEdgesRepository;
    private final CurrentProfile homeUserProfileService;
    private final ActivitiesMembersService activitiesMembersService;
    private final ActivitiesResourcesService activitiesResourcesService;
    private final EventParticipationTicketService eventParticipationTicketService;
    private final EventPayments paymentService;
    private final CheckoutBaskets eventCheckoutBasketService;
    private final CheckoutPricing eventCheckoutPricingService;
    private final ScheduledMessages scheduledMessageTaskService;
    private final EventAffinityScores absoluteAffinityService;
    private final AffinityStatusChanges affinityRecomputeTaskService;
    private final OperationalTelemetry adminTelemetryService;
    private final MongoTemplate mongoTemplate;
    private final AttachmentLifecycle chatAttachmentLifecycleService;
    private final NotificationDelivery notificationOutboxService;
    private final EventInviteNotificationService eventInviteNotificationService;
    private final ObjectProvider<EventScheduler> eventSchedulerProvider;
    private final EventConversations chatService;
    private final ActivitiesEventLeaderboardService activitiesEventLeaderboardService;
    private final EventSlotReadModelService eventSlotReadModelService;
    private final AccessPermissions accessControlService;
    private final ActivityCounters userActivityCountersService;
    private final EventWatchSubscriptionsRepository eventWatchSubscriptionsRepository;
    private final ActivityEventDetailMapper activityEventDetailMapper;
    private final ActivityEventMapper activityEventMapper;
    private final ActivityEventSubEventsMapper activityEventSubEventsMapper;
    private final ActivitySubEventResourceMapper activitySubEventResourceMapper;
    private final ActivitySubEventStageRuntimeMapper activitySubEventStageRuntimeMapper;

    public ActivitiesEventsService(
            Campaigns campaigns,
            ActivityEventsRepository activityEventsRepository,
            ActivitySubEventGroupsRepository activitySubEventGroupsRepository,
            ActivitySubEventResourcesRepository activitySubEventResourcesRepository,
            ActivitySubEventStageRuntimeRepository activitySubEventStageRuntimeRepository,
            ActivityMembersRepository activityMembersRepository,
            ActivityMingleSessionsRepository activityMingleSessionsRepository,
            DiscoveryProfiles usersRepository,
            FriendshipReads friendshipFacts,
            EdgeDirectory userAffinityEdgesRepository,
            CurrentProfile homeUserProfileService,
            ActivitiesMembersService activitiesMembersService,
            ActivitiesResourcesService activitiesResourcesService,
            EventParticipationTicketService eventParticipationTicketService,
            EventPayments paymentService,
            CheckoutBaskets eventCheckoutBasketService,
            CheckoutPricing eventCheckoutPricingService,
            ScheduledMessages scheduledMessageTaskService,
            EventAffinityScores absoluteAffinityService,
            AffinityStatusChanges affinityRecomputeTaskService,
            OperationalTelemetry adminTelemetryService,
            MongoTemplate mongoTemplate,
            AttachmentLifecycle chatAttachmentLifecycleService,
            NotificationDelivery notificationOutboxService,
            EventInviteNotificationService eventInviteNotificationService,
            ObjectProvider<EventScheduler> eventSchedulerProvider,
            EventConversations chatService,
            ActivitiesEventLeaderboardService activitiesEventLeaderboardService,
            EventSlotReadModelService eventSlotReadModelService,
            AccessPermissions accessControlService,
            ActivityCounters userActivityCountersService,
            EventWatchSubscriptionsRepository eventWatchSubscriptionsRepository,
            ActivityEventDetailMapper activityEventDetailMapper,
            ActivityEventMapper activityEventMapper,
            ActivityEventSubEventsMapper activityEventSubEventsMapper,
            ActivitySubEventResourceMapper activitySubEventResourceMapper,
            ActivitySubEventStageRuntimeMapper activitySubEventStageRuntimeMapper,
            EventLifecycleWork lifecycleWork,
            com.raxim.myscoutee.domain.chat.api.ChatDirectory lifecycleChats,
            com.raxim.myscoutee.domain.accounts.api.FollowingEvents followingEvents,
            GroupDirectory groupDirectory,
            @org.springframework.context.annotation.Lazy ContentRegistration contentModeration,
            EventCancellationService eventCancellationService) {
        this.lifecycleWork = lifecycleWork;
        this.lifecycleChats = lifecycleChats;
        this.followingEvents = followingEvents;
        this.groupDirectory = groupDirectory;
        this.contentModeration = contentModeration;
        this.eventCancellationService = eventCancellationService;

        this.campaigns = campaigns;
        this.activityEventsRepository = activityEventsRepository;
        this.activitySubEventGroupsRepository = activitySubEventGroupsRepository;
        this.activitySubEventResourcesRepository = activitySubEventResourcesRepository;
        this.activitySubEventStageRuntimeRepository = activitySubEventStageRuntimeRepository;
        this.activityMembersRepository = activityMembersRepository;
        this.activityMingleSessionsRepository = activityMingleSessionsRepository;
        this.usersRepository = usersRepository;
        this.friendshipFacts = friendshipFacts;
        this.userAffinityEdgesRepository = userAffinityEdgesRepository;
        this.homeUserProfileService = homeUserProfileService;
        this.activitiesMembersService = activitiesMembersService;
        this.activitiesResourcesService = activitiesResourcesService;
        this.eventParticipationTicketService = eventParticipationTicketService;
        this.paymentService = paymentService;
        this.eventCheckoutBasketService = eventCheckoutBasketService;
        this.eventCheckoutPricingService = eventCheckoutPricingService;
        this.scheduledMessageTaskService = scheduledMessageTaskService;
        this.absoluteAffinityService = absoluteAffinityService;
        this.affinityRecomputeTaskService = affinityRecomputeTaskService;
        this.adminTelemetryService = adminTelemetryService;
        this.mongoTemplate = mongoTemplate;
        this.chatAttachmentLifecycleService = chatAttachmentLifecycleService;
        this.notificationOutboxService = notificationOutboxService;
        this.eventInviteNotificationService = eventInviteNotificationService;
        this.eventSchedulerProvider = eventSchedulerProvider;
        this.chatService = chatService;
        this.activitiesEventLeaderboardService = activitiesEventLeaderboardService;
        this.eventSlotReadModelService = eventSlotReadModelService;
        this.accessControlService = accessControlService;
        this.userActivityCountersService = userActivityCountersService;
        this.eventWatchSubscriptionsRepository = eventWatchSubscriptionsRepository;
        this.activityEventDetailMapper = activityEventDetailMapper;
        this.activityEventMapper = activityEventMapper;
        this.activityEventSubEventsMapper = activityEventSubEventsMapper;
        this.activitySubEventResourceMapper = activitySubEventResourceMapper;
        this.activitySubEventStageRuntimeMapper = activitySubEventStageRuntimeMapper;
    }

    private EventQueryContext buildUserQueryContext(ViewerContext viewer) {
        return buildUserQueryContext(viewer, true);
    }

    private EventQueryContext buildUserQueryContext(ViewerContext viewer, boolean includeEdgeWeights) {
        if (viewer == null || !StringUtils.hasText(viewer.userId())) {
            return emptyEventQueryContext();
        }

        List<ActivityEvent> directOwnerRecords = queryDirectOwnerRecords(viewer.userId());
        Set<String> directSourceIds = directOwnerRecords.stream()
                .map(ActivityEvent::getSourceId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);

        Map<String, String> trackedStatusesBySourceId = trackedEventMembershipStatuses(viewer.userId());
        Set<String> trackedSourceIds = visibleActivitySourceIds(trackedStatusesBySourceId);
        Set<String> membershipSourceIds = new LinkedHashSet<>(trackedSourceIds);
        membershipSourceIds.removeAll(directSourceIds);

        List<ActivityEvent> membershipRecords = loadEventDocumentsBySourceIds(membershipSourceIds);
        List<ActivityEvent> scopedEvents = new ArrayList<>(directOwnerRecords.size() + membershipRecords.size());
        scopedEvents.addAll(directOwnerRecords);
        scopedEvents.addAll(membershipRecords);

        return new EventQueryContext(
                scopedEvents,
                scopedEvents,
                buildMemberSnapshotMap(scopedEvents),
                trackedSourceIds,
                trackedStatusesBySourceId,
                pendingPaymentEventSourceIds(viewer.userId(), scopedEvents),
                includeEdgeWeights ? queryEventOwnerEdgeWeights(viewer, scopedEvents) : Map.of());
    }

    private EventQueryContext buildDirectOwnerQueryContext(ViewerContext viewer) {
        if (viewer == null || !StringUtils.hasText(viewer.userId())) {
            return emptyEventQueryContext();
        }
        List<ActivityEvent> directOwnerRecords = queryDirectOwnerRecords(viewer.userId());
        return new EventQueryContext(
                directOwnerRecords,
                directOwnerRecords,
                buildMemberSnapshotMap(directOwnerRecords),
                activitiesMembersService.findTrackedEventSourceIdsForUser(viewer.userId()),
                trackedEventMembershipStatuses(viewer.userId()),
                Set.of(),
                Map.of());
    }

    private EventQueryContext buildAttendingQueryContext(ViewerContext viewer) {
        if (viewer == null || !StringUtils.hasText(viewer.userId())) {
            return emptyEventQueryContext();
        }
        Map<String, String> trackedStatusesBySourceId = trackedEventMembershipStatuses(viewer.userId());
        Set<String> trackedSourceIds = visibleActivitySourceIds(trackedStatusesBySourceId);
        List<ActivityEvent> preferredRecords = computePreferredEventRecords(loadEventDocumentsBySourceIds(trackedSourceIds));
        Map<String, ActivitiesMembersService.OwnerMembersSnapshot> snapshotsBySourceId = buildMemberSnapshotMap(preferredRecords);
        EventQueryContext snapshotContext = new EventQueryContext(
                preferredRecords,
                preferredRecords,
                snapshotsBySourceId,
                trackedSourceIds,
                trackedStatusesBySourceId,
                pendingPaymentEventSourceIds(viewer.userId(), preferredRecords),
                Map.of());
        List<ActivityEvent> attendingRecords = withEventQueryContext(snapshotContext, () -> preferredRecords.stream()
                .filter(record -> !viewer.userId().equals(normalizeId(record.getCreatorUserId())))
                .filter(record -> !Boolean.TRUE.equals(record.getIsTrashed()))
                .filter(record -> isTrackedAttendingMembershipStatus(trackedStatusesBySourceId.get(normalizeId(record.getSourceId()))))
                .map(record -> buildMembershipProjection(viewer.userId(), record))
                .toList());
        return new EventQueryContext(
                attendingRecords,
                attendingRecords,
                snapshotsBySourceId,
                trackedSourceIds,
                trackedStatusesBySourceId,
                snapshotContext.pendingPaymentEventSourceIds(),
                Map.of());
    }

    private EventQueryContext buildDirectOwnerListCardQueryContext(ViewerContext viewer) {
        if (viewer == null || !StringUtils.hasText(viewer.userId())) {
            return emptyEventQueryContext();
        }
        List<ActivityEvent> directOwnerRecords = queryDirectOwnerListCardRecords(viewer.userId());
        return new EventQueryContext(
                directOwnerRecords,
                directOwnerRecords,
                Map.of(),
                Set.of(),
                Map.of(),
                Set.of(),
                Map.of());
    }

    private EventQueryContext buildUserListCardQueryContext(ViewerContext viewer, boolean includeEdgeWeights) {
        return buildUserListCardQueryContext(viewer, includeEdgeWeights, false);
    }

    private EventQueryContext buildUserListCardQueryContext(
            ViewerContext viewer,
            boolean includeEdgeWeights,
            boolean includeDeletedMemberships) {
        return buildUserListCardQueryContext(
                viewer,
                includeEdgeWeights,
                includeDeletedMemberships,
                true);
    }

    private EventQueryContext buildUserListCardQueryContext(
            ViewerContext viewer,
            boolean includeEdgeWeights,
            boolean includeDeletedMemberships,
            boolean includePendingPayments) {
        if (viewer == null || !StringUtils.hasText(viewer.userId())) {
            return emptyEventQueryContext();
        }

        List<ActivityEvent> directOwnerRecords = queryDirectOwnerListCardRecords(viewer.userId());
        Set<String> directSourceIds = directOwnerRecords.stream()
                .map(ActivityEvent::getSourceId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);

        Map<String, String> trackedStatusesBySourceId = trackedEventMembershipStatuses(viewer.userId(), includeDeletedMemberships);
        LinkedHashSet<String> membershipSourceIds = new LinkedHashSet<>(trackedStatusesBySourceId.keySet());
        membershipSourceIds.removeAll(directSourceIds);

        List<ActivityEvent> membershipRecords = loadEventListCardDocumentsBySourceIds(membershipSourceIds);
        Set<String> watchedSourceIds = watchedEventSourceIds(viewer.userId());
        List<ActivityEvent> watchedRecords = loadEventListCardDocumentsBySourceIds(watchedSourceIds);
        List<ActivityEvent> scopedRecords = new ArrayList<>(directOwnerRecords.size() + membershipRecords.size() + watchedRecords.size());
        scopedRecords.addAll(directOwnerRecords);
        scopedRecords.addAll(membershipRecords);
        watchedRecords.stream()
                .filter(this::isRootActivityRecord)
                .filter(record -> !isTrashStatus(record))
                .forEach(scopedRecords::add);

        return new EventQueryContext(
                scopedRecords,
                scopedRecords,
                Map.of(),
                trackedStatusesBySourceId.keySet(),
                trackedStatusesBySourceId,
                includePendingPayments
                        ? pendingPaymentEventSourceIds(viewer.userId(), scopedRecords)
                        : Set.of(),
                includeEdgeWeights ? queryEventOwnerEdgeWeights(viewer, scopedRecords) : Map.of(),
                watchedSourceIds);
    }

    private EventQueryContext buildAttendingListCardQueryContext(ViewerContext viewer) {
        if (viewer == null || !StringUtils.hasText(viewer.userId())) {
            return emptyEventQueryContext();
        }
        Map<String, String> trackedStatusesBySourceId = trackedEventMembershipStatuses(viewer.userId());
        List<ActivityEvent> preferredRecords = computePreferredEventRecords(loadEventListCardDocumentsBySourceIds(trackedStatusesBySourceId.keySet()));
        EventQueryContext context = new EventQueryContext(
                preferredRecords,
                preferredRecords,
                Map.of(),
                trackedStatusesBySourceId.keySet(),
                trackedStatusesBySourceId,
                pendingPaymentEventSourceIds(viewer.userId(), preferredRecords),
                Map.of());
        List<ActivityEvent> attendingRecords = withEventQueryContext(context, () -> preferredRecords.stream()
                .filter(record -> !viewer.userId().equals(normalizeId(record.getCreatorUserId())))
                .filter(record -> !Boolean.TRUE.equals(record.getIsTrashed()))
                .filter(record -> isTrackedAttendingMembershipStatus(trackedStatusesBySourceId.get(normalizeId(record.getSourceId()))))
                .map(record -> buildMembershipProjection(viewer.userId(), record))
                .toList());
        return new EventQueryContext(
                attendingRecords,
                attendingRecords,
                Map.of(),
                trackedStatusesBySourceId.keySet(),
                trackedStatusesBySourceId,
                context.pendingPaymentEventSourceIds(),
                Map.of());
    }

    private EventQueryContext emptyEventQueryContext() {
        return new EventQueryContext(List.of(), List.of(), Map.of(), Set.of(), Map.of(), Set.of(), Map.of());
    }

    private <T> T withEventQueryContext(EventQueryContext context, Supplier<T> action) {
        EventQueryContext previous = ACTIVE_CONTEXT.get();
        try {
            ACTIVE_CONTEXT.set(context);
            return action.get();
        } finally {
            if (previous == null) {
                ACTIVE_CONTEXT.remove();
            } else {
                ACTIVE_CONTEXT.set(previous);
            }
        }
    }

    private EventQueryContext buildExploreQueryContext(ViewerContext viewer) {
        return buildExploreQueryContext(viewer, true);
    }

    private EventQueryContext buildExploreQueryContext(ViewerContext viewer, boolean includeEdgeWeights) {
        return buildExploreQueryContext(viewer, includeEdgeWeights, queryCanonicalExploreRecords());
    }

    private EventQueryContext buildExplorePageQueryContext(ViewerContext viewer, boolean includeEdgeWeights) {
        return buildExploreQueryContext(viewer, includeEdgeWeights, queryCanonicalExplorePageRecords());
    }

    private EventQueryContext buildExploreQueryContext(
            ViewerContext viewer,
            boolean includeEdgeWeights,
            List<ActivityEvent> allEvents) {
        List<ActivityEvent> scopedEvents = allEvents == null ? List.of() : allEvents;
        LinkedHashSet<String> trackedSourceIds = new LinkedHashSet<>();
        Map<String, String> trackedStatusesBySourceId = Map.of();
        if (viewer != null && StringUtils.hasText(viewer.userId())) {
            trackedStatusesBySourceId = trackedEventMembershipStatuses(viewer.userId());
            trackedSourceIds.addAll(trackedStatusesBySourceId.keySet());
            queryDirectOwnerRecords(viewer.userId()).stream()
                    .map(ActivityEvent::getSourceId)
                    .map(ActivityEventMapper::normalizeId)
                    .filter(StringUtils::hasText)
                    .forEach(trackedSourceIds::add);
        }
        CheckoutBaskets.CheckoutCardStates checkoutStates = checkoutCardStates(viewer == null ? null : viewer.userId(), scopedEvents);
        Map<String, String> checkoutResultStatesBySourceId = checkoutStates.resultStates();
        return new EventQueryContext(
                scopedEvents,
                scopedEvents,
                new LinkedHashMap<>(),
                trackedSourceIds,
                trackedStatusesBySourceId,
                checkoutResultStatesBySourceId,
                Set.of(),
                includeEdgeWeights ? queryEventOwnerEdgeWeights(viewer, scopedEvents) : Map.of(),
                viewer == null ? Set.of() : watchedEventSourceIds(viewer.userId()))
                .withCheckoutPendingReasons(checkoutStates.pendingReasons());
    }

    private Map<String, String> trackedEventMembershipStatuses(String userId) {
        return trackedEventMembershipStatuses(userId, false);
    }

    private Map<String, String> trackedEventMembershipStatuses(String userId, boolean includeDeleted) {
        Map<String, String> rawStatuses = activitiesMembersService.findTrackedEventMembershipStatusesForUser(userId, includeDeleted);
        if (rawStatuses == null || rawStatuses.isEmpty()) {
            return Map.of();
        }
        Map<String, String> statusesBySourceId = new LinkedHashMap<>();
        for (Map.Entry<String, String> entry : rawStatuses.entrySet()) {
            String sourceId = normalizeId(entry.getKey());
            String status = safeText(entry.getValue());
            if (StringUtils.hasText(sourceId)
                    && (MEMBER_STATUS_ACCEPTED.equals(status)
                    || MEMBER_STATUS_PENDING.equals(status)
                    || MEMBER_STATUS_INVITED.equals(status)
                    || (includeDeleted && MEMBER_STATUS_DELETED.equals(status)))) {
                statusesBySourceId.put(sourceId, status);
            }
        }
        return statusesBySourceId;
    }

    private Set<String> pendingPaymentEventSourceIds(String userId, Collection<ActivityEvent> records) {
        String normalizedUserId = normalizeId(userId);
        if (!StringUtils.hasText(normalizedUserId) || records == null || records.isEmpty()) {
            return Set.of();
        }
        List<String> ticketedSourceIds = records.stream()
                .filter(Objects::nonNull)
                .filter(record -> Boolean.TRUE.equals(record.getTicketing()))
                .map(ActivityEvent::getSourceId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .distinct()
                .toList();
        if (ticketedSourceIds.isEmpty()) {
            return Set.of();
        }
        Set<String> pendingSourceIds =
                paymentService.findPendingEventJoinSourceIds(normalizedUserId, ticketedSourceIds);
        return pendingSourceIds == null || pendingSourceIds.isEmpty()
                ? Set.of()
                : Set.copyOf(pendingSourceIds);
    }

    private Set<String> visibleActivitySourceIds(Map<String, String> statusesBySourceId) {
        Set<String> sourceIds = statusesBySourceId == null
                ? new LinkedHashSet<>()
                : new LinkedHashSet<>(statusesBySourceId.keySet());
        if (sourceIds.isEmpty()) {
            return sourceIds;
        }
        for (ActivityEvent record : loadEventDocumentsBySourceIds(sourceIds)) {
            if (isGeneratedSlotRecord(record)) {
                String parentEventId = normalizeId(record.getParentEventId());
                if (StringUtils.hasText(parentEventId)) {
                    sourceIds.add(parentEventId);
                    sourceIds.remove(normalizeId(record.getSourceId()));
                }
            }
        }
        return sourceIds;
    }

    private boolean isTrackedAttendingMembershipStatus(String status) {
        String normalized = safeText(status);
        return MEMBER_STATUS_ACCEPTED.equals(normalized) || MEMBER_STATUS_PENDING.equals(normalized);
    }

    private Map<String, Double> queryEventOwnerEdgeWeights(ViewerContext viewer, Collection<ActivityEvent> records) {
        if (viewer == null || !StringUtils.hasText(viewer.userId())) {
            return Map.of();
        }
        LinkedHashSet<String> userIds = new LinkedHashSet<>();
        userIds.add(viewer.userId());
        for (ActivityEvent record : records == null ? List.<ActivityEvent>of() : records) {
            String ownerUserId = resolveEventOwnerUserId(record);
            if (StringUtils.hasText(ownerUserId)) {
                userIds.add(ownerUserId);
            }
        }
        return queryAffinityEdgeWeights(userIds);
    }

    private Map<String, Double> queryAffinityEdgeWeights(Collection<String> userIds) {
        List<String> normalizedUserIds = userIds == null
                ? List.of()
                : userIds.stream()
                        .map(ActivityEventMapper::normalizeId)
                        .filter(StringUtils::hasText)
                        .distinct()
                        .toList();
        if (normalizedUserIds.isEmpty()) {
            return Map.of();
        }

        Map<String, Double> weightsByPairKey = com.raxim.myscoutee.domain.affinity.api.EdgeDirectory.weightsByPairKey(
                userAffinityEdgesRepository.findRelevantByUserIds(normalizedUserIds));
        return weightsByPairKey;
    }



    private Map<String, ActivitiesMembersService.OwnerMembersSnapshot> buildMemberSnapshotMap(List<ActivityEvent> records) {
        Map<String, ActivityEvent> preferredBySourceId = new LinkedHashMap<>();
        for (ActivityEvent record : computePreferredEventRecords(records)) {
            String sourceId = normalizeId(record.getSourceId());
            if (StringUtils.hasText(sourceId)) {
                preferredBySourceId.put(sourceId, record);
            }
        }
        for (ActivityEvent record : records == null ? List.<ActivityEvent>of() : records) {
            String sourceId = normalizeId(record == null ? null : record.getSourceId());
            if (StringUtils.hasText(sourceId)) {
                preferredBySourceId.putIfAbsent(sourceId, record);
            }
        }
        if (preferredBySourceId.isEmpty()) {
            return new LinkedHashMap<>();
        }
        Map<String, ActivitiesMembersService.OwnerMembersSnapshot> snapshots =
                activitiesMembersService.buildBatchEventSnapshots(preferredBySourceId);
        return snapshots == null ? new LinkedHashMap<>() : new LinkedHashMap<>(snapshots);
    }

    public boolean isPagedExploreRequest(EventsExploreQueryDto request) {
        return request != null
                && (request.limit() != null
                        || StringUtils.hasText(request.cursor())
                        || StringUtils.hasText(request.order())
                        || StringUtils.hasText(request.view())
                        || request.friendsOnly() != null
                        || request.openSpotsOnly() != null
                        || StringUtils.hasText(request.topic())
                        || StringUtils.hasText(request.mode())
                        || (request.excludedSourceIds() != null && !request.excludedSourceIds().isEmpty()));
    }

    public List<EventDto> queryItemsByUser(String requestedUserId) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        if (viewer == null) {
            return List.of();
        }
        try {
            ACTIVE_CONTEXT.set(buildUserQueryContext(viewer));
            return queryUserRecords(viewer).stream()
                    .map(record -> toEventDto(record, viewer))
                    .filter(Objects::nonNull)
                    .sorted(listItemComparator())
                    .toList();
        } finally {
            ACTIVE_CONTEXT.remove();
        }
    }

    /** Calendar entries use concrete slot memberships, rather than the activity list's parent projection. */
    public List<EventDto> queryCalendarItemsByUser(String requestedUserId) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        if (viewer == null) return List.of();
        EventQueryContext base = buildUserQueryContext(viewer, false);
        Map<String, ActivityEvent> parents = new LinkedHashMap<>();
        for (ActivityEvent record : computePreferredEventRecords(base.allEvents())) {
            if (isSlotParentRecord(record)) parents.put(normalizeId(record.getSourceId()), record);
        }
        Map<String, ActivityEvent> storedSlots = new LinkedHashMap<>();
        if (!parents.isEmpty()) {
            for (ActivityEvent slot : computePreferredEventRecords(activityEventsRepository.findByParentEventIdIn(parents.keySet()))) {
                if (!"tournament-room".equalsIgnoreCase(safeText(slot.getEventType()))) {
                    storedSlots.put(normalizeId(slot.getSourceId()), slot);
                }
            }
        }
        List<ActivityEvent> candidates = new ArrayList<>();
        for (ActivityEvent parent : parents.values()) {
            if (!ActivityEvent.STATUS_ACTIVE.equals(parent.getStatus())
                    || StringUtils.hasText(parent.getCancelledAtIso())
                    || List.of("under-review", "blocked", "rejected").contains(safeText(parent.getModerationStatus()))) continue;
            String cursor = null;
            do {
                EventSubEventsSlotPage page = activityEventSubEventsMapper.toSlotPage(parent.getSourceId(), parent,
                        new EventSubEventsQueryDto(viewer.userId(), parent.getSourceId(), "upcoming", null,
                                null, null, null, false, null, 240, cursor));
                for (EventSubEventsSlotDto slot : page.slots()) {
                    String id = normalizeId(slot.slotSourceId());
                    if (!StringUtils.hasText(id)) continue;
                    ActivityEvent stored = storedSlots.get(id);
                    ActivityEvent entry = cloneDocument(stored == null ? parent : stored);
                    entry.setSourceId(id);
                    entry.setStartAtIso(slot.startAt());
                    entry.setEndAtIso(slot.endAt());
                    entry.setSlotsEnabled(false);
                    entry.setParentEventId(parent.getSourceId());
                    entry.setEventType("slot");
                    entry.setOrganizerUserId(StringUtils.hasText(parent.getOrganizerUserId())
                            ? parent.getOrganizerUserId() : parent.getCreatorUserId());
                    candidates.add(entry);
                }
                cursor = page.nextCursor();
            } while (StringUtils.hasText(cursor));
        }
        List<ActivityEvent> scoped = new ArrayList<>(base.allEvents());
        scoped.addAll(candidates);
        EventQueryContext context = new EventQueryContext(scoped, scoped, buildMemberSnapshotMap(scoped),
                base.trackedEventSourceIds(), base.trackedEventStatusesBySourceId(),
                pendingPaymentEventSourceIds(viewer.userId(), scoped), Map.of());
        return withEventQueryContext(context, () -> {
            candidates.addAll(queryUserRecords(viewer).stream()
                    .filter(record -> !Boolean.TRUE.equals(record.getSlotsEnabled())).toList());
            return candidates.stream().map(record -> toEventDto(record, viewer)).filter(Objects::nonNull)
                    .sorted(listItemComparator()).toList();
        });
    }

    public EventsExplorePageDto queryItemsByUserPage(String requestedUserId, Integer requestedLimit, String cursor) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        if (viewer == null) {
            return new EventsExplorePageDto(List.of(), 0, null);
        }

        return withEventQueryContext(buildUserListCardQueryContext(viewer, false), () -> {
            int limit = normalizePageLimit(requestedLimit, 12);
            List<ActivityEvent> sorted = sortEventRecordsByStart(queryUserRecords(viewer));
            int startIndex = resolveRecordCursorStartIndex(sorted, cursor);
            int endIndex = Math.min(sorted.size(), startIndex + limit);
            List<ActivityEvent> pageRecords = sorted.subList(startIndex, endIndex);
            String nextCursor = endIndex < sorted.size() && !pageRecords.isEmpty()
                    ? serializeCursorId(pageRecords.get(pageRecords.size() - 1).getSourceId())
                    : null;

            return new EventsExplorePageDto(toHydratedEventDtos(viewer, pageRecords), sorted.size(), nextCursor);
        });
    }

    public List<EventDto> queryInvitations(String requestedUserId) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        if (viewer == null) {
            return List.of();
        }
        return withEventQueryContext(buildDirectOwnerQueryContext(viewer), () ->
                queryDirectFilteredRecords(viewer, "invitations", "all").stream()
                        .map(record -> toEventDto(record, viewer))
                        .filter(Objects::nonNull)
                        .sorted(listItemComparator())
                        .toList());
    }

    public EventsExplorePageDto queryInvitationsPage(String requestedUserId, Integer requestedLimit, String cursor) {
        return queryDirectFilterPage(requestedUserId, "invitations", "all", requestedLimit, cursor);
    }

    public List<EventDto> queryAttending(String requestedUserId) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        if (viewer == null) {
            return List.of();
        }
        return withEventQueryContext(buildAttendingQueryContext(viewer), () ->
                allEventDocuments(viewer).stream()
                        .map(record -> toEventDto(record, viewer))
                        .filter(Objects::nonNull)
                        .sorted(listItemComparator())
                        .toList());
    }

    public EventsExplorePageDto queryAttendingPage(String requestedUserId, Integer requestedLimit, String cursor) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        if (viewer == null) {
            return new EventsExplorePageDto(List.of(), 0, null);
        }

        return withEventQueryContext(buildAttendingListCardQueryContext(viewer), () -> {
            int limit = normalizePageLimit(requestedLimit, 12);
            List<ActivityEvent> sorted = sortEventRecordsByStart(allEventDocuments(viewer).stream()
                    .filter(Objects::nonNull)
                    .toList());
            int startIndex = resolveRecordCursorStartIndex(sorted, cursor);
            int endIndex = Math.min(sorted.size(), startIndex + limit);
            List<ActivityEvent> pageRecords = sorted.subList(startIndex, endIndex);
            String nextCursor = endIndex < sorted.size() && !pageRecords.isEmpty()
                    ? serializeCursorId(pageRecords.get(pageRecords.size() - 1).getSourceId())
                    : null;
            return new EventsExplorePageDto(toHydratedEventDtos(viewer, pageRecords), sorted.size(), nextCursor);
        });
    }

    public List<EventDto> queryHosting(String requestedUserId) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        if (viewer == null) {
            return List.of();
        }
        return withEventQueryContext(buildDirectOwnerQueryContext(viewer), () ->
                queryDirectFilteredRecords(viewer, "my-events", "all").stream()
                        .map(record -> toEventDto(record, viewer))
                        .filter(Objects::nonNull)
                        .sorted(listItemComparator())
                        .toList());
    }

    public EventsExplorePageDto queryHostingPage(String requestedUserId, Integer requestedLimit, String cursor) {
        return queryDirectFilterPage(requestedUserId, "my-events", "all", requestedLimit, cursor);
    }

    public List<EventDto> queryTrash(String requestedUserId) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        if (viewer == null) {
            return List.of();
        }
        EventsFilterRequestDto request = new EventsFilterRequestDto(
                requestedUserId, "trash", "all", null, null, null, null, null, null, null, null);
        return withEventQueryContext(buildUserListCardQueryContext(viewer, false, true, false), () ->
                queryFilteredRecords(viewer, request).stream()
                        .map(record -> toEventDto(record, viewer))
                        .filter(Objects::nonNull)
                        .sorted(listItemComparator())
                        .toList());
    }

    public EventsExplorePageDto queryTrashPage(String requestedUserId, Integer requestedLimit, String cursor) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        if (viewer == null) {
            return new EventsExplorePageDto(List.of(), 0, null);
        }
        EventsFilterRequestDto request = new EventsFilterRequestDto(
                requestedUserId, "trash", "all", null, null, null, requestedLimit, cursor, null, null, null);
        return withEventQueryContext(buildUserListCardQueryContext(viewer, false, true, false), () -> {
            int limit = normalizePageLimit(requestedLimit, 12);
            List<ActivityEvent> sorted = sortEventRecordsByStart(queryFilteredRecords(viewer, request));
            int startIndex = resolveRecordCursorStartIndex(sorted, cursor);
            int endIndex = Math.min(sorted.size(), startIndex + limit);
            List<ActivityEvent> pageRecords = sorted.subList(startIndex, endIndex);
            String nextCursor = endIndex < sorted.size() && !pageRecords.isEmpty()
                    ? serializeCursorId(pageRecords.get(pageRecords.size() - 1).getSourceId())
                    : null;
            return new EventsExplorePageDto(toHydratedEventDtos(viewer, pageRecords), sorted.size(), nextCursor);
        });
    }

    private EventsExplorePageDto queryDirectFilterPage(
            String requestedUserId,
            String filter,
            String hostingPublicationFilter,
            Integer requestedLimit,
            String cursor) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        if (viewer == null) {
            return new EventsExplorePageDto(List.of(), 0, null);
        }
        EventsFilterRequestDto request = new EventsFilterRequestDto(
                viewer.userId(),
                filter,
                hostingPublicationFilter,
                "recent",
                "date",
                "day",
                requestedLimit,
                cursor,
                null,
                null,
                null);
        return withEventQueryContext(buildDirectOwnerListCardQueryContext(viewer), () ->
                pageDirectFilteredRecords(viewer, filter, hostingPublicationFilter, request));
    }

    public EventListPageDto queryActivitiesEventListPage(EventsFilterRequestDto request) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        if (viewer == null) {
            return new EventListPageDto(List.of(), 0, null);
        }
        String filter = normalizeActivityListFilter(request == null ? null : request.filter());
        String hostingPublicationFilter = normalizeHostingPublicationFilter(request == null ? null : request.hostingPublicationFilter());
        EventListPageDto page;
        if ("trash".equals(filter)) {
            EventQueryContext context = buildUserListCardQueryContext(
                    viewer,
                    needsActivitiesAffinityEdges(request),
                    true,
                    false);
            page = withEventQueryContext(context, () ->
                    pageEventListRecords(viewer, queryFilteredRecords(viewer, request), request));
        } else if (usesDirectOwnerListFilter(filter)) {
            page = withEventQueryContext(buildDirectOwnerListCardQueryContext(viewer), () ->
                    pageEventListRecords(viewer, queryDirectFilteredRecords(viewer, filter, hostingPublicationFilter), request));
        } else {
            EventQueryContext context = buildUserListCardQueryContext(viewer, needsActivitiesAffinityEdges(request));
            page = withEventQueryContext(context, () ->
                    pageEventListRecords(viewer, queryFilteredRecords(viewer, request), request));
        }
        return new EventListPageDto(
                page.records(),
                page.total(),
                page.nextCursor(),
                page.items(),
                userActivityCountersService.readStoredEventCounters(viewer.userId()));
    }

    public EventDetailDto loadEventDetailById(String requestedUserId, String eventId) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        String sourceId = normalizeId(eventId);
        if (viewer == null || !StringUtils.hasText(sourceId)) {
            return null;
        }
        ActivityEvent preferred = findPreferredEventDetailRecord(sourceId);
        return preferred == null || !canViewerLoadEventDetail(preferred, viewer.userId())
                ? null
                : activityEventDetailMapper.toDto(preferred, new ActivityEventDetailMapper.MappingContext(
                        isViewerAdmin(preferred, viewer.userId()) ? "hosting" : "events"));
    }

    public EventInvitationContextDto loadInvitationContext(String requestedUserId, String eventId) {
        EventDetailDto record = loadEventDetailById(requestedUserId, eventId);
        if (record == null) {
            return null;
        }
        return new EventInvitationContextDto(
                record,
                activitiesMembersService.queryMembers(OWNER_TYPE_EVENT, record.id(), false),
                eventCheckoutBasketService.loadBasketByEvent(requestedUserId, record.id()),
                eventCheckoutPricingService.vipPricingOffer(record.id(), requestedUserId));
    }

    public EventCheckoutSlotsResultDto loadCheckoutSlots(EventCheckoutSlotsQueryDto request) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        String sourceId = normalizeId(request == null ? null : request.eventId());
        if (viewer == null || !StringUtils.hasText(sourceId)) {
            return null;
        }
        ActivityEvent selected = preferredSubEventsDefinitionRecord(loadEventDocumentsBySourceIds(List.of(sourceId)), viewer.userId());
        if (selected == null) {
            return null;
        }
        String parentEventId = isGeneratedSlotRecord(selected)
                ? firstNonBlank(selected.getParentEventId(), selected.getSourceId())
                : selected.getSourceId();
        if (!StringUtils.hasText(parentEventId)) {
            return null;
        }
        eventSlotReadModelService.refreshForChangedSourceIds(List.of(parentEventId));
        ActivityEvent parent = preferredSubEventsDefinitionRecord(loadEventDocumentsBySourceIds(List.of(parentEventId)), viewer.userId());
        if (parent == null) {
            parent = selected;
        }
        ActivityEvent checkoutParent = parent;
        EventCheckoutBasketDto checkoutBasket = eventCheckoutBasketService.loadBasketByEvent(viewer.userId(), parentEventId);
        Map<String, Integer> slotReservations = eventCheckoutBasketService.activeSlotReservationCountsByEvent(parentEventId);
        Map<String, Integer> optionalReservations = eventCheckoutBasketService.activeOptionalReservationCountsByEvent(parentEventId);
        boolean basketView = "basket".equalsIgnoreCase(safeText(request == null ? null : request.view()));

        List<EventSlotOccurrenceDto> allSlots = cloneSlotOccurrences(checkoutParent.getUpcomingSlots()).stream()
                .filter(Objects::nonNull)
                .filter(slot -> checkoutSlotMatchesOrder(slot, request))
                .filter(slot -> basketView || checkoutSlotOverlapsRange(slot, request))
                .sorted((left, right) -> checkoutSlotDirection(request)
                        * Long.compare(toSortableDate(left.startAtIso()), toSortableDate(right.startAtIso())))
                .toList();
        Set<String> bookedSlotIds = acceptedParticipantOwnerIds(
                OWNER_TYPE_EVENT,
                allSlots.stream()
                        .map(EventSlotOccurrenceDto::id)
                        .toList(),
                viewer.userId());
        List<EventCheckoutSlotDto> allSlotDtos = allSlots.stream()
                .map(slot -> toCheckoutSlotDto(
                        checkoutParent,
                        slot,
                        slotReservations.getOrDefault(normalizeId(slot.id()), 0),
                        bookedSlotIds.contains(normalizeId(slot.id()))))
                .toList();
        List<EventCheckoutSlotDayDto> days = checkoutSlotDayDtos(allSlotDtos);
        Map<String, EventCheckoutSlotDto> allSlotDtosById = new LinkedHashMap<>();
        for (EventCheckoutSlotDto slotDto : allSlotDtos) {
            String slotId = normalizeId(slotDto == null ? null : slotDto.id());
            if (StringUtils.hasText(slotId)) {
                allSlotDtosById.put(slotId, slotDto);
            }
        }
        List<EventCheckoutSlotDto> basketSlotDtos = checkoutBasket == null
                ? List.of()
                : (checkoutBasket.items() == null ? List.<EventCheckoutBasketItemDto>of() : checkoutBasket.items()).stream()
                        .filter(Objects::nonNull)
                        .filter(item -> "event".equals(safeText(item.kind())))
                        .filter(item -> StringUtils.hasText(normalizeId(item.slotSourceId())))
                        .map(item -> isSucceededCheckoutResult(item.resultState())
                                ? checkoutSlotDtoFromBasketItem(checkoutParent, item)
                                : allSlotDtosById.getOrDefault(
                                        normalizeId(item.slotSourceId()),
                                        checkoutSlotDtoFromBasketItem(checkoutParent, item)))
                        .filter(Objects::nonNull)
                        .sorted((left, right) -> checkoutSlotDirection(request)
                                * Long.compare(toSortableDate(left.startAtIso()), toSortableDate(right.startAtIso())))
                        .toList();
        List<EventCheckoutSlotDto> pageSource = basketView ? basketSlotDtos : allSlotDtos;
        int offset = checkoutCursorOffset(request == null ? null : request.cursor());
        int limit = Math.max(1, Math.min(60, request == null || request.limit() == null ? 15 : request.limit()));
        int from = Math.min(offset, pageSource.size());
        int to = Math.min(pageSource.size(), from + limit);
        String nextCursor = to < pageSource.size() ? Integer.toString(to) : null;
        String currency = pageSource.stream()
                .map(EventCheckoutSlotDto::currency)
                .filter(StringUtils::hasText)
                .findFirst()
                .or(() -> allSlotDtos.stream()
                        .map(EventCheckoutSlotDto::currency)
                        .filter(StringUtils::hasText)
                        .findFirst())
                .orElseGet(() -> checkoutPricingCurrency(checkoutParent.getPricing()));
        return new EventCheckoutSlotsResultDto(
                parentEventId,
                checkoutParent.getMode(),
                days,
                pageSource.subList(from, to),
                pageSource.size(),
                nextCursor,
                currency,
                checkoutOptionalSubEventDtos(checkoutParent, optionalReservations, currency),
                checkoutBasket);
    }

    private EventCheckoutSlotDto toCheckoutSlotDto(
            ActivityEvent parent,
            EventSlotOccurrenceDto slot,
            int reservedCount,
            boolean bookedByViewer) {
        CheckoutSlotPricing pricing = resolveCheckoutSlotPricing(parent == null ? null : parent.getPricing(), parent, slot);
        int capacityTotal = normalizeCount(slot == null ? null : slot.capacityTotal());
        int acceptedMembers = normalizeCount(slot == null ? null : slot.acceptedMembers());
        int pendingMembers = normalizeCount(slot == null ? null : slot.pendingMembers());
        int activeReservations = Math.max(0, reservedCount);
        int availableSlots = Math.max(0, capacityTotal - acceptedMembers - pendingMembers - activeReservations);
        return new EventCheckoutSlotDto(
                slot == null ? "" : slot.id(),
                slot == null ? "" : slot.parentEventId(),
                slot == null ? "" : slot.id(),
                slot == null ? null : slot.slotTemplateId(),
                slot == null ? null : slot.title(),
                slot == null ? null : slot.timeframe(),
                slot == null ? null : slot.startAtIso(),
                slot == null ? null : slot.endAtIso(),
                capacityTotal,
                acceptedMembers,
                pendingMembers,
                availableSlots,
                bookedByViewer,
                pricing.amount(),
                pricing.currency(),
                pricing.rows());
    }

    private EventCheckoutSlotDto checkoutSlotDtoFromBasketItem(ActivityEvent parent, EventCheckoutBasketItemDto item) {
        String slotSourceId = normalizeId(item == null ? null : item.slotSourceId());
        if (item == null || !StringUtils.hasText(slotSourceId)) {
            return null;
        }
        String selectedDateKey = safeText(item.selectedDateKey());
        int quantity = Math.max(1, item.quantity() == null ? 1 : item.quantity());
        return new EventCheckoutSlotDto(
                slotSourceId,
                parent == null ? "" : parent.getSourceId(),
                slotSourceId,
                item.slotTemplateId(),
                parent == null ? null : parent.getTitle(),
                firstNonBlank(item.detail(), parent == null ? null : parent.getTimeframe(), "Selected slot"),
                StringUtils.hasText(selectedDateKey) ? selectedDateKey + "T00:00:00.000Z" : parent == null ? null : parent.getStartAtIso(),
                StringUtils.hasText(selectedDateKey) ? selectedDateKey + "T23:59:59.000Z" : parent == null ? null : parent.getEndAtIso(),
                quantity,
                0,
                0,
                quantity,
                isSucceededCheckoutResult(item.resultState()),
                Math.max(0d, item.amount() == null ? 0d : item.amount()),
                firstNonBlank(item.currency(), parent == null ? null : checkoutPricingCurrency(parent.getPricing()), "USD"),
                item.pricingSummaryRows() == null ? List.of() : item.pricingSummaryRows());
    }

    private boolean isSucceededCheckoutResult(String resultState) {
        return "succeeded".equals(safeText(resultState));
    }

    private List<EventCheckoutOptionalSubEventDto> checkoutOptionalSubEventDtos(
            ActivityEvent parent,
            Map<String, Integer> reservations,
            String fallbackCurrency) {
        if (parent == null || !Boolean.TRUE.equals(parent.getSubEventsEnabled())) {
            return List.of();
        }
        Map<String, SubEventDefinitionDto> definitionsById = new LinkedHashMap<>();
        addCheckoutOptionalDefinitions(definitionsById, parent.getSubEventDefinitions());
        for (EventSlotTemplateDto template : parent.getSlotTemplates() == null ? List.<EventSlotTemplateDto>of() : parent.getSlotTemplates()) {
            addCheckoutOptionalDefinitions(definitionsById, template == null ? null : template.subEventDefinitions());
        }
        return definitionsById.values().stream()
                .filter(Objects::nonNull)
                .filter(item -> Boolean.TRUE.equals(item.optional()))
                .map(item -> toCheckoutOptionalSubEventDto(
                        item,
                        reservations == null ? 0 : reservations.getOrDefault(normalizeId(item.id()), 0),
                        fallbackCurrency))
                .toList();
    }

    private void addCheckoutOptionalDefinitions(
            Map<String, SubEventDefinitionDto> target,
            List<SubEventDefinitionDto> definitions) {
        if (target == null) {
            return;
        }
        int index = 0;
        for (SubEventDefinitionDto definition : definitions == null ? List.<SubEventDefinitionDto>of() : definitions) {
            String id = firstNonBlank(definition == null ? null : definition.id(), fallbackSubEventId(index));
            index += 1;
            if (definition == null || !StringUtils.hasText(id) || target.containsKey(id)) {
                continue;
            }
            target.put(id, definition);
        }
    }

    private EventCheckoutOptionalSubEventDto toCheckoutOptionalSubEventDto(
            SubEventDefinitionDto definition,
            int reservedCount,
            String fallbackCurrency) {
        CheckoutSlotPricing pricing = resolveCheckoutOptionalSubEventPricing(definition, fallbackCurrency);
        int capacityTotal = normalizeCount(definition == null ? null : definition.capacityMax());
        int normalizedReservedCount = Math.max(0, reservedCount);
        return new EventCheckoutOptionalSubEventDto(
                definition == null ? "" : firstNonBlank(definition.id(), "optional"),
                definition == null ? "Optional sub event" : firstNonBlank(definition.name(), definition.id(), "Optional sub event"),
                definition == null ? null : definition.description(),
                null,
                null,
                capacityTotal,
                normalizedReservedCount,
                Math.max(0, capacityTotal - normalizedReservedCount),
                pricing.amount(),
                pricing.currency(),
                pricing.rows());
    }

    private List<EventCheckoutSlotDayDto> checkoutSlotDayDtos(List<EventCheckoutSlotDto> slots) {
        Map<String, CheckoutSlotDayAccumulator> grouped = new LinkedHashMap<>();
        for (EventCheckoutSlotDto slot : slots == null ? List.<EventCheckoutSlotDto>of() : slots) {
            String dateKey = checkoutSlotDateKey(slot == null ? null : slot.startAtIso());
            if (!StringUtils.hasText(dateKey)) {
                continue;
            }
            CheckoutSlotDayAccumulator accumulator = grouped.computeIfAbsent(
                    dateKey,
                    key -> new CheckoutSlotDayAccumulator(slot == null ? "USD" : slot.currency()));
            accumulator.add(slot);
        }
        return grouped.entrySet().stream()
                .map(entry -> entry.getValue().toDto(entry.getKey()))
                .toList();
    }

    private CheckoutSlotPricing resolveCheckoutSlotPricing(
            PricingConfigDto pricing,
            ActivityEvent parent,
            EventSlotOccurrenceDto slot) {
        String currency = checkoutPricingCurrency(pricing);
        if (pricing == null || Boolean.FALSE.equals(pricing.enabled())) {
            return new CheckoutSlotPricing(0d, currency, List.of());
        }
        String slotTemplateId = safeText(slot == null ? null : slot.slotTemplateId());
        double previewBase = safeDouble(pricing.basePrice());
        if (Boolean.TRUE.equals(pricing.slotPricingEnabled()) && StringUtils.hasText(slotTemplateId)) {
            previewBase = (pricing.slotOverrides() == null ? List.<com.raxim.myscoutee.common.dto.SharedDtos.PricingSlotOverrideDto>of() : pricing.slotOverrides()).stream()
                    .filter(override -> slotTemplateId.equals(safeText(override == null ? null : override.slotId())))
                    .map(override -> override == null ? null : override.price())
                    .filter(Objects::nonNull)
                    .findFirst()
                    .map(ActivityEventMapper::safeDouble)
                    .orElse(previewBase);
        }
        List<EventCheckoutPricingSummaryRowDto> rows = new ArrayList<>();
        rows.add(new EventCheckoutPricingSummaryRowDto(
                StringUtils.hasText(slotTemplateId) ? "base:" + slotTemplateId : "base",
                StringUtils.hasText(slotTemplateId) ? "Slot base price" : "Base price",
                null,
                roundMoney(previewBase),
                currency,
                1));

        double nextPrice = previewBase;
        int capacityTotal = normalizeCount(slot == null ? null : slot.capacityTotal());
        int acceptedMembers = normalizeCount(slot == null ? null : slot.acceptedMembers());
        int capacityFilledPercent = capacityTotal > 0
                ? (int) Math.round((acceptedMembers / (double) capacityTotal) * 100d)
                : 0;
        double hoursUntilStart = resolveCheckoutHoursUntilStart(slot == null ? null : slot.startAtIso());

        if (checkoutPricingModeMatches(pricing.mode(), "demand-based", "hybrid") && Boolean.TRUE.equals(pricing.demandRulesEnabled())) {
            for (PricingDemandRuleDto rule : pricing.demandRules() == null ? List.<PricingDemandRuleDto>of() : pricing.demandRules()) {
                if (!matchesCheckoutDemandRule(rule, capacityFilledPercent, slotTemplateId)) {
                    continue;
                }
                double previousPrice = nextPrice;
                nextPrice = applyCheckoutPricingAction(nextPrice, rule.action());
                rows.add(new EventCheckoutPricingSummaryRowDto(
                        "demand:" + firstNonBlank(rule.id(), UUID.randomUUID().toString()),
                        "Demand pricing",
                        describeCheckoutPricingAction(rule.action()),
                        roundMoney(nextPrice - previousPrice),
                        currency,
                        1));
            }
        }
        if (checkoutPricingModeMatches(pricing.mode(), "time-based", "hybrid") && Boolean.TRUE.equals(pricing.timeRulesEnabled())) {
            for (PricingTimeRuleDto rule : pricing.timeRules() == null ? List.<PricingTimeRuleDto>of() : pricing.timeRules()) {
                if (!matchesCheckoutTimeRule(rule, hoursUntilStart, slotTemplateId, slot == null ? null : slot.startAtIso())) {
                    continue;
                }
                double previousPrice = nextPrice;
                nextPrice = applyCheckoutPricingAction(nextPrice, rule.action());
                rows.add(new EventCheckoutPricingSummaryRowDto(
                        "time:" + firstNonBlank(rule.id(), UUID.randomUUID().toString()),
                        "Time pricing",
                        describeCheckoutPricingAction(rule.action()),
                        roundMoney(nextPrice - previousPrice),
                        currency,
                        1));
            }
        }

        if (pricing.minPrice() != null) {
            double previousPrice = nextPrice;
            nextPrice = Math.max(safeDouble(pricing.minPrice()), nextPrice);
            if (nextPrice != previousPrice) {
                rows.add(new EventCheckoutPricingSummaryRowDto("min-price", "Minimum price", null, roundMoney(nextPrice - previousPrice), currency, 1));
            }
        }
        if (pricing.maxPrice() != null) {
            double previousPrice = nextPrice;
            nextPrice = Math.min(safeDouble(pricing.maxPrice()), nextPrice);
            if (nextPrice != previousPrice) {
                rows.add(new EventCheckoutPricingSummaryRowDto("max-price", "Maximum price", null, roundMoney(nextPrice - previousPrice), currency, 1));
            }
        }
        return new CheckoutSlotPricing(roundMoney(nextPrice), currency, rows);
    }

    private CheckoutSlotPricing resolveCheckoutOptionalSubEventPricing(
            SubEventDefinitionDto definition,
            String fallbackCurrency) {
        PricingConfigDto pricing = definition == null ? null : definition.pricing();
        String currency = pricing == null || !StringUtils.hasText(safeText(pricing.currency()))
                ? firstNonBlank(fallbackCurrency, "USD")
                : checkoutPricingCurrency(pricing);
        if (pricing == null || Boolean.FALSE.equals(pricing.enabled())) {
            return new CheckoutSlotPricing(0d, currency, List.of());
        }
        double amount = roundMoney(Math.max(0d, safeDouble(pricing.basePrice())));
        return new CheckoutSlotPricing(
                amount,
                currency,
                List.of(new EventCheckoutPricingSummaryRowDto(
                        "subevent:" + firstNonBlank(definition.id(), "optional") + ":base",
                        firstNonBlank(definition.name(), "Optional sub event"),
                        null,
                        amount,
                        currency,
                        1)));
    }

    private String checkoutPricingCurrency(PricingConfigDto pricing) {
        String currency = safeText(pricing == null ? null : pricing.currency()).toUpperCase(Locale.ROOT);
        return StringUtils.hasText(currency) ? currency : "USD";
    }

    private boolean checkoutPricingModeMatches(String value, String... expected) {
        String normalized = safeText(value).toLowerCase(Locale.ROOT);
        if (!StringUtils.hasText(normalized)) {
            normalized = "fixed";
        }
        for (String candidate : expected == null ? new String[0] : expected) {
            if (normalized.equals(safeText(candidate).toLowerCase(Locale.ROOT))) {
                return true;
            }
        }
        return false;
    }

    private boolean matchesCheckoutDemandRule(PricingDemandRuleDto rule, int capacityFilledPercent, String slotTemplateId) {
        if (rule == null) {
            return false;
        }
        if ("selected_slots".equals(safeText(rule.appliesTo())) && !checkoutRuleIncludesSlot(rule.slotIds(), slotTemplateId)) {
            return false;
        }
        int threshold = normalizeCount(rule.capacityFilledPercent());
        return "lte".equals(safeText(rule.operator()))
                ? capacityFilledPercent <= threshold
                : capacityFilledPercent >= threshold;
    }

    private boolean matchesCheckoutTimeRule(PricingTimeRuleDto rule, double hoursUntilStart, String slotTemplateId, String startAtIso) {
        if (rule == null) {
            return false;
        }
        if ("selected_slots".equals(safeText(rule.appliesTo())) && !checkoutRuleIncludesSlot(rule.slotIds(), slotTemplateId)) {
            return false;
        }
        String trigger = safeText(rule.trigger());
        if ("specific_date".equals(trigger)) {
            String start = safeText(rule.specificDateStart());
            String end = safeText(rule.specificDateEnd());
            String comparisonDate = safeText(startAtIso).length() >= 10 ? safeText(startAtIso).substring(0, 10) : "";
            return StringUtils.hasText(start)
                    && StringUtils.hasText(end)
                    && StringUtils.hasText(comparisonDate)
                    && comparisonDate.compareTo(start) >= 0
                    && comparisonDate.compareTo(end) <= 0;
        }
        double value = Math.max(0d, safeDouble(rule.offsetValue()));
        if ("hours_before_start".equals(trigger)) {
            return hoursUntilStart <= value;
        }
        return hoursUntilStart <= value * 24d;
    }

    private boolean checkoutRuleIncludesSlot(List<String> slotIds, String slotTemplateId) {
        String normalizedSlotTemplateId = safeText(slotTemplateId);
        return StringUtils.hasText(normalizedSlotTemplateId)
                && (slotIds == null ? List.<String>of() : slotIds).stream()
                        .anyMatch(item -> normalizedSlotTemplateId.equals(safeText(item)));
    }

    private double applyCheckoutPricingAction(double currentPrice, PricingActionDto action) {
        if (action == null) {
            return Math.max(0d, currentPrice);
        }
        double value = safeDouble(action.value());
        return switch (safeText(action.kind())) {
            case "set_exact_price" -> Math.max(0d, value);
            case "increase_amount" -> Math.max(0d, currentPrice + value);
            case "decrease_amount" -> Math.max(0d, currentPrice - value);
            case "decrease_percent" -> Math.max(0d, currentPrice * (1d - (value / 100d)));
            default -> Math.max(0d, currentPrice * (1d + (value / 100d)));
        };
    }

    private String describeCheckoutPricingAction(PricingActionDto action) {
        double value = action == null ? 0d : safeDouble(action.value());
        return switch (safeText(action == null ? null : action.kind())) {
            case "set_exact_price" -> "Set to " + roundMoney(value);
            case "increase_amount" -> "+" + roundMoney(value);
            case "decrease_amount" -> "-" + roundMoney(value);
            case "decrease_percent" -> "-" + roundMoney(value) + "%";
            default -> "+" + roundMoney(value) + "%";
        };
    }

    private double roundMoney(double value) {
        return Math.round(value * 100d) / 100d;
    }

    private double resolveCheckoutHoursUntilStart(String startAtIso) {
        long startMs = toSortableDate(startAtIso);
        if (startMs <= 0L) {
            return 0d;
        }
        return Math.max(0d, Math.round((startMs - System.currentTimeMillis()) / (60d * 60d * 1000d)));
    }

    private boolean checkoutSlotMatchesOrder(EventSlotOccurrenceDto slot, EventCheckoutSlotsQueryDto query) {
        long end = toSortableDate(slot == null ? null : slot.endAtIso());
        if (end <= 0L) {
            end = toSortableDate(slot == null ? null : slot.startAtIso());
        }
        if (end <= 0L) {
            return false;
        }
        boolean past = end <= System.currentTimeMillis();
        return "past".equalsIgnoreCase(safeText(query == null ? null : query.order())) ? past : !past;
    }

    private boolean checkoutSlotOverlapsRange(EventSlotOccurrenceDto slot, EventCheckoutSlotsQueryDto query) {
        LocalDate rangeStart = checkoutQueryDate(firstNonBlank(query == null ? null : query.rangeStart(), query == null ? null : query.anchorDate()));
        LocalDate rangeEnd = checkoutQueryDate(query == null ? null : query.rangeEnd());
        if (checkoutQueryIsUpcomingFromDate(query, rangeStart, rangeEnd)) {
            rangeEnd = null;
        }
        if (rangeStart == null && rangeEnd == null) {
            return true;
        }
        long startMs = toSortableDate(slot == null ? null : slot.startAtIso());
        long endMs = toSortableDate(slot == null ? null : slot.endAtIso());
        if (endMs <= 0L) {
            endMs = startMs;
        }
        if (rangeStart != null && endMs < rangeStart.atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli()) {
            return false;
        }
        if (rangeEnd != null && startMs > rangeEnd.atTime(23, 59, 59, 999_000_000).toInstant(ZoneOffset.UTC).toEpochMilli()) {
            return false;
        }
        return true;
    }

    private boolean checkoutQueryIsUpcomingFromDate(EventCheckoutSlotsQueryDto query, LocalDate rangeStart, LocalDate rangeEnd) {
        return rangeStart != null
                && rangeStart.equals(rangeEnd)
                && "day".equalsIgnoreCase(safeText(query == null ? null : query.view()))
                && !"past".equalsIgnoreCase(safeText(query == null ? null : query.order()));
    }

    private int checkoutSlotDirection(EventCheckoutSlotsQueryDto query) {
        return "past".equalsIgnoreCase(safeText(query == null ? null : query.order())) ? -1 : 1;
    }

    private LocalDate checkoutQueryDate(String value) {
        String text = safeText(value);
        if (!StringUtils.hasText(text)) {
            return null;
        }
        try {
            return LocalDate.parse(text.length() > 10 ? text.substring(0, 10) : text);
        } catch (DateTimeParseException ignored) {
            return null;
        }
    }

    private String checkoutSlotDateKey(String startAtIso) {
        long startMs = toSortableDate(startAtIso);
        return startMs <= 0L ? "" : Instant.ofEpochMilli(startMs).atZone(ZoneOffset.UTC).toLocalDate().toString();
    }

    private int checkoutCursorOffset(String cursor) {
        try {
            return Math.max(0, Integer.parseInt(safeText(cursor)));
        } catch (NumberFormatException ignored) {
            return 0;
        }
    }

    public EventSubEventsResultDto loadSubEventsById(EventSubEventsQueryDto request) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        String sourceId = normalizeId(request == null ? null : request.eventId());
        if (request == null || viewer == null || !StringUtils.hasText(sourceId)) {
            return null;
        }
        ActivityEvent selected = preferredSubEventsDefinitionRecord(loadEventDocumentsBySourceIds(List.of(sourceId)), viewer.userId());
        if (selected == null) {
            return null;
        }
        String parentEventId = isGeneratedSlotRecord(selected)
                ? firstNonBlank(selected.getParentEventId(), selected.getSourceId())
                : selected.getSourceId();
        ActivityEvent parent = preferredSubEventsDefinitionRecord(loadEventDocumentsBySourceIds(List.of(parentEventId)), viewer.userId());
        if (parent == null) {
            parent = selected;
        }
        boolean calendarQuery = activityEventSubEventsMapper.isCalendarQuery(request);
        EventSubEventsSlotPage page = calendarQuery
                ? activityEventSubEventsMapper.toCalendarSlots(parentEventId, parent, request)
                : activityEventSubEventsMapper.toSlotPage(parentEventId, parent, request);
        List<EventSubEventsSlotDto> baseSlots = page.slots();
        if (baseSlots.isEmpty()) {
            EventSubEventsSlotDto mainEventRuntimeSlot = mainEventRuntimeSlot(parent);
            if (mainEventRuntimeSlot != null && (!StringUtils.hasText(request.calendarTimeZone())
                    || activityEventSubEventsMapper.slotOverlapsQuery(mainEventRuntimeSlot, request))) {
                baseSlots = List.of(mainEventRuntimeSlot);
                page = new EventSubEventsSlotPage(baseSlots, 1, null);
            }
        }
        if (Boolean.TRUE.equals(request.participantOnly())) {
            baseSlots = containsMainEventRuntime(baseSlots)
                    ? filterMainEventRuntimeByAcceptedParticipation(baseSlots, parentEventId, viewer.userId())
                    : filterSubEventSlotsByAcceptedParticipation(baseSlots, viewer.userId());
        }
        // Count only authorized slots, before loading resource/stage details for sparse cells.
        int visibleCalendarTotal = baseSlots.size();
        var calendar = calendarQuery ? activityEventSubEventsMapper.compactCalendarSlots(baseSlots, request) : null;
        if (calendar != null) baseSlots = calendar.slots();
        SubEventStateLookups lookups = activityEventSubEventsMapper.subEventStateLookups(baseSlots, viewer.userId());
        Map<String, ActivitySubEventResourceStateDto> resourceRecordsByKey =
                resourceRecordsByKey(lookups.resourceLookups());
        Map<String, ActivitySubEventStageRuntimeStateDto> stageRuntimeByKey = subEventStageRuntimeRecordsByKey(
                lookups.stageRuntimeLookups(),
                viewer.userId());
        List<EventSubEventsSlotDto> slots = activityEventSubEventsMapper.withSubEventStates(
                baseSlots,
                resourceRecordsByKey,
                stageRuntimeByKey,
                viewer.userId());
        return new EventSubEventsResultDto(parent.getMode(), slots, calendarQuery ? visibleCalendarTotal : page.total(), page.nextCursor(),
                accessControlService.canAssignEventResourcesForSubject(parentEventId, viewer.userId()),
                calendar == null ? List.of() : calendar.cells());
    }

    private Map<String, ActivitySubEventResourceStateDto> resourceRecordsByKey(
            List<SubEventResourceLookup> lookups) {
        if (lookups == null || lookups.isEmpty()) {
            return Map.of();
        }
        Set<String> ownerIds = lookups.stream()
                .filter(Objects::nonNull)
                .map(SubEventResourceLookup::ownerId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
        Set<String> assetOwnerUserIds = lookups.stream()
                .filter(Objects::nonNull)
                .map(SubEventResourceLookup::assetOwnerUserId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
        Set<String> requestedKeys = lookups.stream()
                .filter(Objects::nonNull)
                .map(lookup -> activityEventSubEventsMapper.subEventResourceRecordKey(
                        lookup.ownerId(),
                        lookup.subEventId(),
                        lookup.assetOwnerUserId()))
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
        if (ownerIds.isEmpty() || assetOwnerUserIds.isEmpty() || requestedKeys.isEmpty()) {
            return Map.of();
        }
        Map<String, ActivitySubEventResourceStateDto> result = new LinkedHashMap<>();
        for (ActivitySubEventResource record : activitySubEventResourcesRepository
                .findByOwnerIdInAndAssetOwnerUserIdInAndStatusNot(
                        ownerIds,
                        assetOwnerUserIds,
                        RUNTIME_STATUS_DELETED)) {
            ActivitySubEventResourceStateDto state = activitySubEventResourceMapper.toDto(record);
            if (state == null) {
                continue;
            }
            String key = activityEventSubEventsMapper.subEventResourceRecordKey(
                    state.ownerId(),
                    state.subEventId(),
                    state.assetOwnerUserId());
            if (requestedKeys.contains(key)) {
                result.put(key, state);
            }
        }
        return result;
    }

    private EventSubEventsSlotDto mainEventRuntimeSlot(ActivityEvent parent) {
        String eventId = normalizeId(parent == null ? null : parent.getSourceId());
        if (!StringUtils.hasText(eventId) || !isChildlessMainEventRuntimeOwner(parent)) {
            return null;
        }
        ActivityMainEventRuntime runtime = mongoTemplate.findOne(
                Query.query(Criteria.where("eventId").is(eventId)
                        .and("runtimeKind").is(MAIN_EVENT_RUNTIME_KIND)
                        .and("status").ne(RUNTIME_STATUS_DELETED)),
                ActivityMainEventRuntime.class);
        if (runtime == null) {
            return null;
        }
        ActivitiesMembersService.OwnerMembersSnapshot members =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, eventId);
        int acceptedMembers = members == null
                ? normalizeCount(parent.getAcceptedMembers())
                : members.acceptedMembers();
        int pendingMembers = members == null
                ? normalizeCount(parent.getPendingMembers())
                : members.pendingMembers();
        String runtimeId = firstNonBlank(runtime.getRecordId(), runtime.getId());
        SubEventItemDto item = new SubEventItemDto(
                runtimeId,
                firstNonBlank(runtime.getTitle(), parent.getTitle()),
                firstNonBlank(runtime.getDescription(), parent.getSubtitle()),
                firstNonBlank(runtime.getStartAtIso(), parent.getStartAtIso()),
                firstNonBlank(runtime.getEndAtIso(), parent.getEndAtIso()),
                firstNonBlank(runtime.getLocation(), parent.getLocation()),
                firstNonBlank(runtime.getCreatedByUserId(), parent.getCreatorUserId()),
                null,
                null,
                null,
                null,
                false,
                parent.getPricing(),
                parent.getCapacityMin(),
                parent.getCapacityMax(),
                acceptedMembers,
                pendingMembers,
                0,
                0,
                0,
                0,
                0,
                0,
                null,
                null,
                null,
                null,
                null,
                null,
                null,
                null,
                0,
                0,
                null,
                null,
                null,
                null,
                null,
                null,
                List.of(),
                MAIN_EVENT_RUNTIME_KIND,
                eventId);
        return new EventSubEventsSlotDto(
                runtimeId,
                eventId,
                null,
                null,
                firstNonBlank(runtime.getTitle(), parent.getTitle()),
                firstNonBlank(runtime.getTimeframe(), parent.getTimeframe()),
                firstNonBlank(runtime.getStartAtIso(), parent.getStartAtIso()),
                firstNonBlank(runtime.getEndAtIso(), parent.getEndAtIso()),
                List.of(item));
    }

    private boolean containsMainEventRuntime(List<EventSubEventsSlotDto> slots) {
        return slots != null && slots.stream()
                .filter(Objects::nonNull)
                .flatMap(slot -> slot.subEventItems() == null
                        ? java.util.stream.Stream.<SubEventItemDto>empty()
                        : slot.subEventItems().stream())
                .anyMatch(item -> MAIN_EVENT_RUNTIME_KIND.equals(item == null ? null : item.runtimeKind()));
    }

    private List<EventSubEventsSlotDto> filterMainEventRuntimeByAcceptedParticipation(
            List<EventSubEventsSlotDto> slots,
            String eventId,
            String userId) {
        ActivitiesMembersService.OwnerMembersSnapshot members =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, normalizeId(eventId));
        String normalizedUserId = normalizeId(userId);
        return members != null
                && StringUtils.hasText(normalizedUserId)
                && normalizeIds(members.acceptedMemberUserIds()).contains(normalizedUserId)
                        ? slots
                        : List.of();
    }

    private void syncMainEventRuntimeItem(ActivityEvent event, String actorUserId) {
        String eventId = normalizeId(event == null ? null : event.getSourceId());
        if (!StringUtils.hasText(eventId)) {
            return;
        }
        Query query = Query.query(Criteria.where("eventId").is(eventId)
                .and("runtimeKind").is(MAIN_EVENT_RUNTIME_KIND));
        ActivityMainEventRuntime existing = mongoTemplate.findOne(query, ActivityMainEventRuntime.class);
        String nowIso = Instant.now().toString();
        if (!isChildlessMainEventRuntimeOwner(event)) {
            if (existing != null && !RUNTIME_STATUS_DELETED.equals(safeText(existing.getStatus()))) {
                existing.setStatus(RUNTIME_STATUS_DELETED);
                existing.setUpdatedDate(nowIso);
                existing.setUpdatedUser(actorUserId);
                mongoTemplate.save(existing);
            }
            return;
        }
        if (matchesMainEventRuntime(existing, event, eventId)) {
            return;
        }

        ActivityMainEventRuntime runtime = existing == null ? new ActivityMainEventRuntime() : existing;
        if (!StringUtils.hasText(runtime.getId())) {
            runtime.setId(new ObjectId().toHexString());
        }
        if (!StringUtils.hasText(runtime.getRecordId())) {
            runtime.setRecordId("main-event:" + eventId);
        }
        if (!StringUtils.hasText(runtime.getSyncKey())) {
            runtime.setSyncKey(UUID.randomUUID().toString());
        }
        if (!StringUtils.hasText(runtime.getCreatedDate())) {
            runtime.setCreatedDate(nowIso);
            runtime.setCreatedUser(actorUserId);
        }
        runtime.setStatus(ActivityEvent.STATUS_ACTIVE);
        runtime.setRuntimeKind(MAIN_EVENT_RUNTIME_KIND);
        runtime.setEventId(eventId);
        runtime.setOwnerId(eventId);
        runtime.setSubEventId(null);
        runtime.setTitle(safeText(event.getTitle()));
        runtime.setDescription(safeText(event.getSubtitle()));
        runtime.setTimeframe(safeText(event.getTimeframe()));
        runtime.setStartAtIso(safeText(event.getStartAtIso()));
        runtime.setEndAtIso(safeText(event.getEndAtIso()));
        runtime.setLocation(safeText(event.getLocation()));
        runtime.setCreatedByUserId(normalizeId(event.getCreatorUserId()));
        runtime.setUpdatedDate(nowIso);
        runtime.setUpdatedUser(actorUserId);
        mongoTemplate.save(runtime);
    }

    private boolean matchesMainEventRuntime(
            ActivityMainEventRuntime runtime,
            ActivityEvent event,
            String eventId) {
        return runtime != null
                && StringUtils.hasText(runtime.getId())
                && StringUtils.hasText(runtime.getRecordId())
                && StringUtils.hasText(runtime.getSyncKey())
                && ActivityEvent.STATUS_ACTIVE.equals(safeText(runtime.getStatus()))
                && MAIN_EVENT_RUNTIME_KIND.equals(safeText(runtime.getRuntimeKind()))
                && Objects.equals(eventId, normalizeId(runtime.getEventId()))
                && Objects.equals(eventId, normalizeId(runtime.getOwnerId()))
                && !StringUtils.hasText(normalizeId(runtime.getSubEventId()))
                && Objects.equals(safeText(event.getTitle()), safeText(runtime.getTitle()))
                && Objects.equals(safeText(event.getSubtitle()), safeText(runtime.getDescription()))
                && Objects.equals(safeText(event.getTimeframe()), safeText(runtime.getTimeframe()))
                && Objects.equals(safeText(event.getStartAtIso()), safeText(runtime.getStartAtIso()))
                && Objects.equals(safeText(event.getEndAtIso()), safeText(runtime.getEndAtIso()))
                && Objects.equals(safeText(event.getLocation()), safeText(runtime.getLocation()))
                && Objects.equals(normalizeId(event.getCreatorUserId()), normalizeId(runtime.getCreatedByUserId()));
    }

    private boolean isChildlessMainEventRuntimeOwner(ActivityEvent event) {
        if (event == null
                || Boolean.TRUE.equals(event.getGenerated())
                || hasActiveSlotDefinitions(event)
                || hasActiveSubEventDefinitions(event)) {
            return false;
        }
        String status = safeText(event.getStatus());
        return !RUNTIME_STATUS_DELETED.equals(status)
                && !ActivityEvent.STATUS_TRASHED.equals(status)
                && !ActivityEvent.STATUS_INACTIVE.equals(status);
    }

    private boolean hasActiveSlotDefinitions(ActivityEvent event) {
        return event != null
                && Boolean.TRUE.equals(event.getSlotsEnabled())
                && event.getSlotTemplates() != null
                && event.getSlotTemplates().stream()
                        .filter(Objects::nonNull)
                        .anyMatch(template -> !Boolean.TRUE.equals(template.closed()));
    }

    private boolean hasActiveSubEventDefinitions(ActivityEvent event) {
        if (event == null || !Boolean.TRUE.equals(event.getSubEventsEnabled())) {
            return false;
        }
        boolean hasDefinitions = event.getSubEventDefinitions() != null
                && event.getSubEventDefinitions().stream().anyMatch(Objects::nonNull);
        boolean hasRuntimeItems = event.getSubEvents() != null
                && event.getSubEvents().stream().anyMatch(Objects::nonNull);
        return hasDefinitions || hasRuntimeItems;
    }

    private List<EventSubEventsSlotDto> filterSubEventSlotsByAcceptedParticipation(
            List<EventSubEventsSlotDto> slots,
            String userId) {
        String normalizedUserId = normalizeId(userId);
        if (!StringUtils.hasText(normalizedUserId) || slots == null || slots.isEmpty()) {
            return List.of();
        }
        List<SubEventParticipationSlotCandidate> candidates = slots.stream()
                .filter(Objects::nonNull)
                .map(this::subEventParticipationSlotCandidate)
                .toList();
        if (candidates.isEmpty()) {
            return List.of();
        }
        addManualGroupOwnerIds(candidates);
        Set<String> acceptedEventOwnerIds = acceptedParticipantOwnerIds(
                OWNER_TYPE_EVENT,
                candidates.stream()
                        .flatMap(candidate -> candidate.eventOwnerIds.stream())
                        .toList(),
                normalizedUserId);
        Set<String> acceptedSubEventOwnerIds = acceptedParticipantOwnerIds(
                OWNER_TYPE_SUB_EVENT,
                candidates.stream()
                        .flatMap(candidate -> candidate.subEventOwnerIdsByIndex.values().stream())
                        .flatMap(Collection::stream)
                        .toList(),
                normalizedUserId);
        Set<String> acceptedGroupOwnerIds = acceptedParticipantOwnerIds(
                OWNER_TYPE_GROUP,
                candidates.stream()
                        .flatMap(candidate -> candidate.groupOwnerIds.stream())
                        .toList(),
                normalizedUserId);

        List<EventSubEventsSlotDto> filtered = new ArrayList<>();
        for (SubEventParticipationSlotCandidate candidate : candidates) {
            List<SubEventItemDto> items = candidate.items();
            boolean hasSlotParticipation = intersects(candidate.eventOwnerIds, acceptedEventOwnerIds)
                    || intersects(candidate.groupOwnerIds, acceptedGroupOwnerIds)
                    || hasTournamentSubEventParticipation(candidate, acceptedSubEventOwnerIds);
            if (hasSlotParticipation) {
                filtered.add(candidate.slot);
                continue;
            }
            List<SubEventItemDto> filteredItems = new ArrayList<>();
            for (int index = 0; index < items.size(); index += 1) {
                if (intersects(candidate.subEventOwnerIdsByIndex.get(index), acceptedSubEventOwnerIds)) {
                    filteredItems.add(items.get(index));
                }
            }
            if (!filteredItems.isEmpty()) {
                filtered.add(withSubEventItems(candidate.slot, filteredItems));
            }
        }
        return filtered;
    }

    private SubEventParticipationSlotCandidate subEventParticipationSlotCandidate(EventSubEventsSlotDto slot) {
        SubEventParticipationSlotCandidate candidate = new SubEventParticipationSlotCandidate(slot);
        String slotOwnerId = subEventParticipantSlotOwnerId(slot);
        boolean concreteSlot = isConcreteSubEventSlot(slot);
        candidate.eventOwnerIds.addAll(uniqueParticipantOwnerIds(
                slotOwnerId,
                concreteSlot ? null : slot == null ? null : slot.parentEventId(),
                slot == null ? null : slot.slotSourceId(),
                slot == null ? null : slot.id()));
        List<SubEventItemDto> items = candidate.items();
        for (int index = 0; index < items.size(); index += 1) {
            SubEventItemDto item = items.get(index);
            String subEventId = subEventParticipantItemId(item, index);
            candidate.subEventOwnerIdsByIndex.put(index, new LinkedHashSet<>(
                    subEventParticipantOwnerIds(candidate.eventOwnerIds, subEventId)));
            candidate.groupOwnerIds.addAll(generatedGroupParticipantOwnerIds(subEventId, item == null ? null : item.groupsCount()));
        }
        return candidate;
    }

    private void addManualGroupOwnerIds(List<SubEventParticipationSlotCandidate> candidates) {
        List<SubEventStageRuntimeLookup> runtimeRefs = new ArrayList<>();
        for (SubEventParticipationSlotCandidate candidate : candidates == null ? List.<SubEventParticipationSlotCandidate>of() : candidates) {
            String slotOwnerId = subEventParticipantSlotOwnerId(candidate.slot);
            if (!StringUtils.hasText(slotOwnerId)) {
                continue;
            }
            List<SubEventItemDto> items = candidate.items();
            for (int index = 0; index < items.size(); index += 1) {
                String subEventId = subEventParticipantItemId(items.get(index), index);
                if (StringUtils.hasText(subEventId)) {
                    runtimeRefs.add(new SubEventStageRuntimeLookup(slotOwnerId, subEventId));
                }
            }
        }
        Map<String, ActivitySubEventStageRuntime> runtimeByKey = subEventStageRuntimeDocumentsByKey(runtimeRefs);
        Set<String> runtimeOwnerIds = runtimeByKey.values().stream()
                .map(ActivitySubEventStageRuntime::getId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
        if (runtimeOwnerIds.isEmpty()) {
            return;
        }
        Map<String, List<String>> groupIdsByRuntimeOwnerId = new LinkedHashMap<>();
        List<ActivitySubEventGroup> groups = activitySubEventGroupsRepository
                .findByOwnerIdInAndStatusNot(runtimeOwnerIds, RUNTIME_STATUS_DELETED);
        for (ActivitySubEventGroup group : groups == null ? List.<ActivitySubEventGroup>of() : groups) {
            String ownerId = normalizeId(group == null ? null : group.getOwnerId());
            String groupId = normalizeId(group == null ? null : group.getGroupId());
            if (!StringUtils.hasText(ownerId) || !StringUtils.hasText(groupId)) {
                continue;
            }
            groupIdsByRuntimeOwnerId.computeIfAbsent(ownerId, ignored -> new ArrayList<>()).add(groupId);
        }
        if (groupIdsByRuntimeOwnerId.isEmpty()) {
            return;
        }
        for (SubEventParticipationSlotCandidate candidate : candidates) {
            String slotOwnerId = subEventParticipantSlotOwnerId(candidate.slot);
            if (!StringUtils.hasText(slotOwnerId)) {
                continue;
            }
            List<SubEventItemDto> items = candidate.items();
            for (int index = 0; index < items.size(); index += 1) {
                String subEventId = subEventParticipantItemId(items.get(index), index);
                ActivitySubEventStageRuntime runtime = runtimeByKey.get(
                        activityEventSubEventsMapper.subEventStageRuntimeRecordKey(slotOwnerId, subEventId));
                String runtimeOwnerId = normalizeId(runtime == null ? null : runtime.getId());
                if (StringUtils.hasText(runtimeOwnerId)) {
                    candidate.groupOwnerIds.addAll(groupIdsByRuntimeOwnerId.getOrDefault(runtimeOwnerId, List.of()));
                }
            }
        }
    }

    private Map<String, ActivitySubEventStageRuntime> subEventStageRuntimeDocumentsByKey(
            Collection<SubEventStageRuntimeLookup> refs) {
        if (refs == null || refs.isEmpty()) {
            return Map.of();
        }
        Set<String> ownerIds = refs.stream()
                .map(SubEventStageRuntimeLookup::ownerId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
        Set<String> requestedKeys = refs.stream()
                .map(ref -> activityEventSubEventsMapper.subEventStageRuntimeRecordKey(ref.ownerId(), ref.subEventId()))
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
        if (ownerIds.isEmpty() || requestedKeys.isEmpty()) {
            return Map.of();
        }
        Map<String, ActivitySubEventStageRuntime> recordsByKey = new LinkedHashMap<>();
        List<ActivitySubEventStageRuntime> records = activitySubEventStageRuntimeRepository
                .findByOwnerIdInAndStatusNot(ownerIds, RUNTIME_STATUS_DELETED);
        for (ActivitySubEventStageRuntime record : records == null ? List.<ActivitySubEventStageRuntime>of() : records) {
            String key = activityEventSubEventsMapper.subEventStageRuntimeRecordKey(
                    record == null ? null : record.getOwnerId(),
                    record == null ? null : record.getSubEventId());
            if (requestedKeys.contains(key)) {
                recordsByKey.put(key, record);
            }
        }
        return recordsByKey;
    }

    private Set<String> acceptedParticipantOwnerIds(
            String ownerType,
            Collection<String> ownerIds,
            String userId) {
        Set<String> normalizedOwnerIds = ownerIds == null
                ? Set.of()
                : ownerIds.stream()
                        .map(ActivityEventMapper::normalizeId)
                        .filter(StringUtils::hasText)
                        .collect(LinkedHashSet::new, Set::add, Set::addAll);
        String normalizedUserId = normalizeId(userId);
        if (!StringUtils.hasText(ownerType) || normalizedOwnerIds.isEmpty() || !StringUtils.hasText(normalizedUserId)) {
            return Set.of();
        }
        return activityMembersRepository
                .findAcceptedByOwnerTypeOwnerIdInAndUserId(ownerType, normalizedOwnerIds, normalizedUserId, MEMBER_STATUS_ACCEPTED)
                .stream()
                .map(ActivityMember::getOwnerId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
    }

    private boolean hasTournamentSubEventParticipation(
            SubEventParticipationSlotCandidate candidate,
            Set<String> acceptedSubEventOwnerIds) {
        List<SubEventItemDto> items = candidate.items();
        for (int index = 0; index < items.size(); index += 1) {
            if (isTournamentSubEvent(items.get(index))
                    && intersects(candidate.subEventOwnerIdsByIndex.get(index), acceptedSubEventOwnerIds)) {
                return true;
            }
        }
        return false;
    }

    private String subEventParticipantSlotOwnerId(EventSubEventsSlotDto slot) {
        return firstNonBlank(
                slot == null ? null : slot.slotSourceId(),
                slot == null ? null : slot.parentEventId(),
                slot == null ? null : slot.id());
    }

    private boolean isConcreteSubEventSlot(EventSubEventsSlotDto slot) {
        String slotSourceId = normalizeId(slot == null ? null : slot.slotSourceId());
        String parentEventId = normalizeId(slot == null ? null : slot.parentEventId());
        return StringUtils.hasText(slotSourceId) && !slotSourceId.equals(parentEventId);
    }

    private String subEventParticipantItemId(SubEventItemDto item, int index) {
        return firstNonBlank(item == null ? null : item.id(), "subevent-" + (index + 1));
    }

    private List<String> subEventParticipantOwnerIds(Set<String> eventOwnerIds, String subEventId) {
        String normalizedSubEventId = normalizeId(subEventId);
        if (!StringUtils.hasText(normalizedSubEventId)) {
            return List.of();
        }
        List<String> ownerIds = new ArrayList<>();
        ownerIds.add(normalizedSubEventId);
        for (String eventOwnerId : eventOwnerIds == null ? Set.<String>of() : eventOwnerIds) {
            String normalizedEventOwnerId = normalizeId(eventOwnerId);
            if (StringUtils.hasText(normalizedEventOwnerId)) {
                ownerIds.add(normalizedEventOwnerId + ":" + normalizedSubEventId);
            }
        }
        return uniqueParticipantOwnerIds(ownerIds.toArray(String[]::new));
    }

    private List<String> generatedGroupParticipantOwnerIds(String subEventId, Integer groupsCount) {
        String normalizedSubEventId = normalizeId(subEventId);
        int groupCount = Math.max(0, groupsCount == null ? 0 : groupsCount);
        if (!StringUtils.hasText(normalizedSubEventId) || groupCount <= 0) {
            return List.of();
        }
        List<String> ownerIds = new ArrayList<>();
        for (int index = 1; index <= groupCount; index += 1) {
            ownerIds.add(normalizedSubEventId + ":group:" + index);
            ownerIds.add(normalizedSubEventId + "-group-" + index);
        }
        return uniqueParticipantOwnerIds(ownerIds.toArray(String[]::new));
    }

    private boolean intersects(Set<String> ownerIds, Set<String> acceptedOwnerIds) {
        if (ownerIds == null || ownerIds.isEmpty() || acceptedOwnerIds == null || acceptedOwnerIds.isEmpty()) {
            return false;
        }
        for (String ownerId : ownerIds) {
            if (acceptedOwnerIds.contains(normalizeId(ownerId))) {
                return true;
            }
        }
        return false;
    }

    private boolean isTournamentSubEvent(SubEventItemDto item) {
        return item != null
                && (Math.max(0, item.groupsCount() == null ? 0 : item.groupsCount()) > 0
                        || "Score".equalsIgnoreCase(safeText(item.tournamentLeaderboardType()))
                        || "Fifa".equalsIgnoreCase(safeText(item.tournamentLeaderboardType())));
    }

    private EventSubEventsSlotDto withSubEventItems(EventSubEventsSlotDto slot, List<SubEventItemDto> items) {
        return new EventSubEventsSlotDto(
                slot == null ? "" : slot.id(),
                slot == null ? "" : slot.parentEventId(),
                slot == null ? null : slot.slotSourceId(),
                slot == null ? null : slot.slotTemplateId(),
                slot == null ? null : slot.title(),
                slot == null ? null : slot.timeframe(),
                slot == null ? null : slot.startAt(),
                slot == null ? null : slot.endAt(),
                items == null ? List.of() : items);
    }

    private List<String> uniqueParticipantOwnerIds(String... values) {
        if (values == null || values.length == 0) {
            return List.of();
        }
        List<String> result = new ArrayList<>();
        Set<String> seen = new LinkedHashSet<>();
        for (String value : values) {
            String normalized = normalizeId(value);
            if (StringUtils.hasText(normalized) && seen.add(normalized)) {
                result.add(normalized);
            }
        }
        return result;
    }

    private static final class SubEventParticipationSlotCandidate {
        private final EventSubEventsSlotDto slot;
        private final Set<String> eventOwnerIds = new LinkedHashSet<>();
        private final Map<Integer, Set<String>> subEventOwnerIdsByIndex = new LinkedHashMap<>();
        private final Set<String> groupOwnerIds = new LinkedHashSet<>();

        private SubEventParticipationSlotCandidate(EventSubEventsSlotDto slot) {
            this.slot = slot;
        }

        private List<SubEventItemDto> items() {
            return slot == null || slot.subEventItems() == null ? List.of() : slot.subEventItems();
        }
    }

    private ActivityEvent preferredSubEventsDefinitionRecord(List<ActivityEvent> records, String viewerUserId) {
        ActivityEvent best = null;
        int bestScore = Integer.MIN_VALUE;
        for (ActivityEvent record : records == null ? List.<ActivityEvent>of() : records) {
            int score = subEventsDefinitionRecordScore(record, viewerUserId);
            if (best == null || score > bestScore) {
                best = record;
                bestScore = score;
            }
        }
        return best;
    }

    private int subEventsDefinitionRecordScore(ActivityEvent record, String viewerUserId) {
        if (record == null) {
            return Integer.MIN_VALUE;
        }
        String normalizedViewerUserId = normalizeId(viewerUserId);
        int slotTemplateCount = record.getSlotTemplates() == null ? 0 : record.getSlotTemplates().size();
        int definitionCount = record.getSubEventDefinitions() == null ? 0 : record.getSubEventDefinitions().size();
        int runtimeItemCount = record.getSubEvents() == null ? 0 : record.getSubEvents().size();
        int score = 0;
        score += isGeneratedSlotRecord(record) ? -10_000 : 0;
        if (normalizedViewerUserId != null) {
            score += normalizedViewerUserId.equals(normalizeId(record.getOwnerUserId())) ? 2_000 : 0;
            score += normalizedViewerUserId.equals(normalizeId(record.getCreatorUserId())) ? 1_000 : 0;
            score += normalizeIds(record.getAdmins()).contains(normalizedViewerUserId) ? 400 : 0;
        }
        score += Boolean.FALSE.equals(record.getSubEventsEnabled()) ? -500 : 100;
        score += Boolean.TRUE.equals(record.getSlotsEnabled()) ? 500 : 0;
        score += slotTemplateCount * 100;
        score += definitionCount * 40;
        score += runtimeItemCount * 10;
        score += ActivityEvent.STATUS_ACTIVE.equals(safeText(record.getStatus())) ? 5 : 0;
        return score;
    }

    private Map<String, ActivitySubEventStageRuntimeStateDto> subEventStageRuntimeRecordsByKey(
            Collection<SubEventStageRuntimeLookup> refs,
            String viewerUserId) {
        if (refs == null || refs.isEmpty()) {
            return Map.of();
        }
        Set<String> ownerIds = refs.stream()
                .map(SubEventStageRuntimeLookup::ownerId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
        Set<String> requestedKeys = refs.stream()
                .map(ref -> activityEventSubEventsMapper.subEventStageRuntimeRecordKey(ref.ownerId(), ref.subEventId()))
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
        if (ownerIds.isEmpty() || requestedKeys.isEmpty()) {
            return Map.of();
        }
        Map<String, ActivitySubEventStageRuntimeStateDto> recordsByKey = new LinkedHashMap<>();
        List<ActivitySubEventStageRuntime> records = activitySubEventStageRuntimeRepository.findByOwnerIdInAndStatusNot(ownerIds, RUNTIME_STATUS_DELETED);
        for (ActivitySubEventStageRuntime record : records == null ? List.<ActivitySubEventStageRuntime>of() : records) {
            ActivitySubEventStageRuntimeStateDto dto = activitySubEventStageRuntimeMapper.toDto(record, viewerUserId);
            if (dto == null) {
                continue;
            }
            String key = activityEventSubEventsMapper.subEventStageRuntimeRecordKey(dto.ownerId(), dto.subEventId());
            if (requestedKeys.contains(key)) {
                recordsByKey.put(key, dto);
            }
        }
        return recordsByKey;
    }

    public List<EventDto> queryExploreItems(String requestedUserId) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        if (viewer == null) {
            return List.of();
        }
        try {
            ACTIVE_CONTEXT.set(buildExploreQueryContext(viewer));
            List<ActivityEvent> records = computeExploreRecords(viewer);
            return records.stream()
                    .map(record -> toEventDto(record, viewer))
                    .filter(Objects::nonNull)
                    .sorted(Comparator
                            .comparing((EventDto item) -> toSortableDate(item.startAtIso()))
                            .thenComparing(item -> safeText(item.id())))
                    .toList();
        } finally {
            ACTIVE_CONTEXT.remove();
        }
    }

    /** Feed images may link to published events the uploader can already view, including their own/attended events. */
    public List<com.raxim.myscoutee.domain.content.dto.PhotoFeedDtos.EventOption> queryFeedEventOptions(String requestedUserId) {
        ViewerContext viewer = resolveViewer(requestedUserId);
        if (viewer == null) return List.of();
        return withEventQueryContext(buildExplorePageQueryContext(viewer, false), () -> {
            Map<String, ActivityEvent> preferred = new LinkedHashMap<>();
            for (ActivityEvent record : allEventDocuments(viewer)) {
                if (!isCanonicalExploreRecord(record) || !canViewerLoadEventDetail(record, viewer.userId())) continue;
                String id = normalizeId(record.getSourceId());
                ActivityEvent previous = preferred.get(id);
                if (previous == null || shouldPreferExploreRecord(record, previous)) preferred.put(id, record);
            }
            return preferred.values().stream().map(record -> toEventDto(record, viewer))
                    .filter(Objects::nonNull)
                    .sorted(Comparator.comparing((EventDto event) -> safeText(event.startAtIso())).reversed()
                            .thenComparing(EventDto::id))
                    .map(event -> new com.raxim.myscoutee.domain.content.dto.PhotoFeedDtos.EventOption(
                            new com.raxim.myscoutee.domain.media.dto.MediaDtos.ImageEventReference(
                                    event.id(), event.title(), event.creatorUserId(), event.creatorName(), event.location()),
                            event.imageUrl(), event.startAtIso()))
                    .toList();
        });
    }

    public EventsExplorePageDto queryEventExplorePage(EventsExploreQueryDto request) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        if (viewer == null) {
            return new EventsExplorePageDto(List.of(), 0, null);
        }
        String order = normalizeExploreOrder(request == null ? null : request.order());
        String view = normalizeExploreView(request == null ? null : request.view());
        String topic = normalizeTopic(request == null ? null : request.topic());
        String mode = request == null ? "" : safeText(request.mode());
        if (StringUtils.hasText(mode) && !List.of("Casual", "Tournament", "Mingle").contains(mode)) {
            throw new ResponseStatusException(HttpStatus.BAD_REQUEST, "Invalid event mode.");
        }
        Boolean requestedFriendsOnly = request == null ? null : request.friendsOnly();
        Boolean requestedOpenSpotsOnly = request == null ? null : request.openSpotsOnly();
        Integer requestedLimit = request == null ? null : request.limit();
        boolean friendsOnly = Boolean.TRUE.equals(requestedFriendsOnly);
        boolean openSpotsOnly = Boolean.TRUE.equals(requestedOpenSpotsOnly);
        int limit = normalizeLimit(requestedLimit, 10);
        String cursor = request == null ? null : request.cursor();
        Set<String> excludedSourceIds = new LinkedHashSet<>(normalizeIds(request == null ? null : request.excludedSourceIds()));

        boolean followedOnly = request != null && Boolean.TRUE.equals(request.followedOnly());
        Set<String> followedIds = followedOnly
                ? Set.copyOf(followingEvents.organizerIds(viewer.userId()))
                : Set.of();
        return withEventQueryContext(buildExplorePageQueryContext(viewer, "most-relevant".equals(order)), () -> {
            List<EventProjection> sorted = computeExploreRecords(viewer, followedOnly).stream()
                    .filter(record -> !followedOnly || followedIds.contains(record.getCreatorUserId()))
                    .filter(record -> !followedOnly || followingEvents.eligibleEvent(record, viewer.userId(),
                            friendshipFacts.friendIds(viewer.userId()), Instant.now()))
                    .filter(record -> !excludedSourceIds.contains(normalizeId(record.getSourceId())))
                    .filter(record -> !StringUtils.hasText(mode) || mode.equals(normalizeEventMode(record.getMode())))
                    .map(record -> toSortProjection(record, viewer))
                    .filter(Objects::nonNull)
                    .filter(projection -> followedOnly || !hasTrackedUserParticipation(projection.record(), viewer.userId())
                            || hasVisibleCheckoutBasket(projection.record()))
                    .filter(projection -> !friendsOnly || exploreHasFriendGoing(projection.record(), viewer.userId()))
                    .filter(projection -> !openSpotsOnly || exploreHasOpenSpots(projection.record()))
                    .filter(projection -> !StringUtils.hasText(topic) || hasTopic(projection.record(), topic))
                    .sorted((left, right) -> compareExploreProjection(left, right, order, view))
                    .toList();

            int startIndex = resolveCursorStartIndex(sorted, cursor);
            int endIndex = Math.min(sorted.size(), startIndex + limit);
            List<EventProjection> pageProjections = sorted.subList(startIndex, endIndex);
            List<EventDto> records = pageProjections.stream()
                    .map(projection -> toEventDto(projection.record(), viewer))
                    .filter(Objects::nonNull)
                    .toList();
            String nextCursor = endIndex < sorted.size() && !pageProjections.isEmpty()
                    ? serializeCursorId(projectionId(pageProjections.get(pageProjections.size() - 1)))
                    : null;
            Map<String, List<Long>> sortKeys = new LinkedHashMap<>();
            for (EventProjection projection : pageProjections) {
                sortKeys.put(projectionId(projection), buildExploreSortTuple(projection, order, view));
            }
            return new EventsExplorePageDto(records, sorted.size(), nextCursor, sortKeys);
        });
    }

    private final EventCancellationService eventCancellationService;

    public EventParticipationActionResultDto cancel(EventActionRequestDto request) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        String sourceId = request == null ? null : normalizeId(request.sourceId());
        ActivityEvent preferred = findPreferredEventRecord(sourceId);
        if (viewer == null || preferred == null) return null;
        if (isViewerAdmin(preferred, viewer.userId())
                && accessControlService.canCurrentActorDeleteEvent(sourceId)) {
            boolean changed = !StringUtils.hasText(preferred.getCancelledAtIso());
            String now = Instant.now().toString();
            List<ActivityEvent> cancelledDocuments = updateItemState(request, current -> {
                current.setCancellationSessionMode(com.raxim.myscoutee.common.config.mongo.MongoSessionModeContext.currentMode().name());
                if (!StringUtils.hasText(current.getCancelledAtIso())) {
                    current.setCancelledAtIso(now);
                    current.setCancelledByUserId(viewer.userId());
                    current.setCancellationRefundsComplete(false);
                }
            });
            syncStageReminderTasksForSavedEvents(cancelledDocuments, viewer.userId());
            return toLifecycleActionResult(sourceId, "cancel", findPreferredEventRecord(sourceId), true,
                    changed ? null : "already-applied");
        }
        eventCancellationService.requestParticipantCancellation(sourceId, viewer.userId());
        EventParticipationActionResultDto result = removeCheckoutMembershipOnlyWithCounterDelta(request, sourceId);
        return result != null && result.changed() ? result
                : toLifecycleActionResult(sourceId, "cancel", findPreferredEventRecord(sourceId), true, null);
    }

    public EventParticipationActionResultDto trash(EventActionRequestDto request) {
        String sourceId = request == null ? null : normalizeId(request.sourceId());
        String userId = request == null ? null : request.userId();
        if (Boolean.TRUE.equals(request == null ? null : request.removeMembershipOnly())) {
            return removeCheckoutMembershipOnlyWithCounterDelta(request, sourceId);
        }
        boolean organizerLifecycleRequest = isOrganizerLifecycleRequest(request);
        if (!organizerLifecycleRequest) {
            return removeCheckoutMembershipOnlyWithCounterDelta(request, sourceId);
        }
        ActivityEvent preferred = findPreferredEventRecord(sourceId);
        ActivitiesMembersService.OwnerMembersSnapshot beforeSnapshot =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, sourceId);
        UserEventActivityState beforeState = eventActivityState(preferred, beforeSnapshot, userId);
        if (!accessControlService.canCurrentActorDeleteEvent(sourceId)) {
            return withCounterDelta(
                    toLifecycleActionResult(sourceId, "trash", preferred, false, "forbidden"),
                    null);
        }
        boolean changed = preferred != null && !ActivityEvent.STATUS_TRASHED.equals(safeText(preferred.getStatus()));
        maybePostMemberLeftMessage(request);
        maybeApplyLeaveCancellationRefund(request);
        List<ActivityEvent> updated = updateItemState(request, current -> {
            String currentStatus = safeText(current.getStatus());
            if (!ActivityEvent.STATUS_TRASHED.equals(currentStatus)) {
                current.setStatusBeforeSuppression(currentStatus);
            }
            if (!StringUtils.hasText(current.getCancelledAtIso())) {
                current.setCancelledAtIso(Instant.now().toString());
                current.setCancelledByUserId(resolveViewer(request.userId()).userId());
                current.setCancellationSessionMode(com.raxim.myscoutee.common.config.mongo.MongoSessionModeContext.currentMode().name());
                current.setCancellationRefundsComplete(false);
            }
            current.setStatus(ActivityEvent.STATUS_TRASHED);
            current.setTrashedAtIso(Instant.now().toString());
        }, true, lifecyclePlan(sourceId, request.userId(), false, "trashed", "deleted", false, beforeSnapshot));
        syncStageReminderTasksForSavedEvents(updated, request.userId());
        updated.forEach(lifecycleWork::deliver);
        userActivityCountersService.refreshEventCountersForDocuments(updated);
        return withCounterDelta(
                toLifecycleActionResult(sourceId, "trash", findPreferredEventRecord(sourceId), changed, null),
                changed
                        ? eventActivityTransition(beforeState, UserEventActivityState.trash(), false)
                        : null);
    }

    private EventParticipationActionResultDto removeCheckoutMembershipOnlyWithCounterDelta(
            EventActionRequestDto request,
            String sourceId) {
        String userId = request == null ? null : normalizeId(request.userId());
        ActivityEvent preferred = findPreferredEventRecord(sourceId);
        ActivitiesMembersService.OwnerMembersSnapshot beforeSnapshot =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, sourceId);
        UserEventActivityState beforeState = eventActivityState(preferred, beforeSnapshot, userId);
        EventParticipationActionResultDto result = removeCheckoutMembershipOnly(request, sourceId);
        return withCounterDelta(
                result,
                result != null && result.changed()
                        ? eventActivityTransition(beforeState, UserEventActivityState.trash(), false)
                        : null);
    }

    private EventParticipationActionResultDto removeCheckoutMembershipOnly(
            EventActionRequestDto request,
            String sourceId) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        String normalizedSourceId = normalizeId(sourceId);
        String slotSourceId = normalizeId(request == null ? null : request.slotSourceId());
        if (request == null || viewer == null || !StringUtils.hasText(normalizedSourceId)) {
            return null;
        }

        ActivitiesMembersService.OwnerMembersSnapshot sourceSnapshot =
                activitiesMembersService.suppressEventParticipationTree(
                        normalizedSourceId,
                        viewer.userId(),
                        viewer.userId());
        boolean membershipChanged = sourceSnapshot != null && sourceSnapshot.mutationApplied();
        boolean alreadyApplied = !membershipChanged
                && sourceSnapshot != null
                && !sourceSnapshot.hasParticipation(viewer.userId())
                && !sourceSnapshot.hasInvitation(viewer.userId());
        if (membershipChanged || alreadyApplied) {
            String checkoutState = safeText(request.checkoutState());
            if (StringUtils.hasText(checkoutState)) {
                String pendingReason = pendingReasonForCheckoutState(checkoutState, request.pendingReason());
                eventCheckoutBasketService.updateBasketState(new EventCheckoutStateChangeRequestDto(
                        viewer.userId(),
                        normalizedSourceId,
                        slotSourceId,
                        checkoutState,
                        firstNonBlank(request.checkoutResultState(), "deleted"),
                        pendingReason,
                        firstNonBlank(request.checkoutSessionId(), request.paymentSessionId(), null)));
            }
            eventSlotReadModelService.refreshForChangedSourceIds(List.of(normalizedSourceId));
        }

        ActivityEvent refreshed = findPreferredEventRecord(normalizedSourceId);
        return toParticipationLeaveResult(
                normalizedSourceId,
                slotSourceId,
                refreshed,
                sourceSnapshot,
                request,
                membershipChanged,
                alreadyApplied ? "already-applied" : membershipChanged ? null : "leave-not-allowed");
    }

    public EventParticipationActionResultDto publish(EventActionRequestDto request) {
        String sourceId = request == null ? null : normalizeId(request.sourceId());
        String userId = request == null ? null : request.userId();
        ActivityEvent preferred = findPreferredEventRecord(sourceId);
        ActivitiesMembersService.OwnerMembersSnapshot beforeSnapshot =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, sourceId);
        UserEventActivityState beforeState = eventActivityState(preferred, beforeSnapshot, userId);
        if (!accessControlService.canCurrentActorPublishEvent(sourceId)) {
            return withCounterDelta(
                    toLifecycleActionResult(sourceId, "publish", preferred, false, "forbidden"),
                    null);
        }
        boolean reopeningCancellation = preferred != null && StringUtils.hasText(preferred.getCancelledAtIso());
        if (reopeningCancellation) {
            if (!ActivityEvent.STATUS_DRAFT.equals(preferred.getStatus())
                    || !Boolean.TRUE.equals(preferred.getCancellationRefundsComplete())) {
                return toLifecycleActionResult(sourceId, "publish", preferred, false, "event-cancellation-pending");
            }
            activitiesMembersService.retireCancelledEventParticipation(sourceId, userId);
        }
        boolean changed = preferred != null && !ActivityEvent.STATUS_ACTIVE.equals(safeText(preferred.getStatus()));
        boolean firstActorChat = changed && beforeSnapshot != null && beforeSnapshot.acceptedMemberUserIds().contains(userId)
                && lifecycleChats.findByOwnerUserIdAndChatId(userId, sourceId).isEmpty();
        String nowIso = Instant.now().toString();
        List<ActivityEvent> updated = updateItemState(request, current -> {
            current.setStatus(ActivityEvent.STATUS_ACTIVE);
            if (reopeningCancellation) {
                current.setCancelledAtIso(null);
                current.setCancelledByUserId(null);
                current.setCancellationSessionMode(null);
                current.setCancellationRefundsComplete(false);
                current.setRefundEligibleUserIds(List.of());
            }
            current.setSubEvents(ensureTournamentStartReviewStage(current.getSubEvents(), nowIso));
            current.refreshTournamentCurrentStage();
        }, false, changed ? lifecyclePlan(sourceId, userId, true, null, "modified", firstActorChat, beforeSnapshot) : null);
        List<ActivityEvent> publishedDocuments = ensurePublishedEventDocuments(updated, request == null ? null : request.userId());
        if (contentModeration != null && preferred != null && !Boolean.TRUE.equals(preferred.getGenerated())) {
            contentModeration.register("event", sourceId, preferred.getCreatorUserId(), preferred.getTitle(), preferred.getImageUrl());
            publishedDocuments = activityEventsRepository.findBySourceId(sourceId);
        }
        boolean eventChatAdded = false;
        if (changed) {
            eventChatAdded = materializePublishedMainEventChats(publishedDocuments, userId);
            chatService.updateEventChatOwnerStatus(sourceId, ActivityEvent.STATUS_ACTIVE);
            if (eventChatAdded) {
                notifyPublishedPendingInvitees(publishedDocuments, beforeSnapshot, userId);
            }
            schedulePublicWatchlistEventChangedNotification(
                    sourceId,
                    publishedDocuments,
                    List.of("modified"),
                    userId);
            syncStageReminderTasksForSavedEvents(publishedDocuments, userId);
            publishedDocuments.forEach(lifecycleWork::deliver);
            enqueueTournamentStartReviewNotifications(publishedDocuments, userId);
            runInitialAutoInviteBatch(publishedDocuments);
        }
        eventParticipationTicketService.syncParticipationTicketsForEvent(sourceId);
        userActivityCountersService.refreshEventCountersForDocuments(publishedDocuments);
        ActivityEvent refreshed = findPreferredEventRecord(sourceId);
        ActivitiesMembersService.OwnerMembersSnapshot afterSnapshot =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, sourceId);
        return withCounterDelta(
                toLifecycleActionResult(sourceId, "publish", refreshed, changed, null),
                changed
                        ? eventActivityTransition(
                                beforeState,
                                eventActivityState(refreshed, afterSnapshot, userId),
                                false)
                        : null);
    }

    public EventParticipationActionResultDto unpublish(EventActionRequestDto request) {
        String sourceId = request == null ? null : normalizeId(request.sourceId());
        String userId = request == null ? null : request.userId();
        ActivityEvent preferred = findPreferredEventRecord(sourceId);
        ActivitiesMembersService.OwnerMembersSnapshot beforeSnapshot =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, sourceId);
        UserEventActivityState beforeState = eventActivityState(preferred, beforeSnapshot, userId);
        if (!accessControlService.canCurrentActorUnpublishEvent(sourceId)) {
            return withCounterDelta(
                    toLifecycleActionResult(sourceId, "unpublish", preferred, false, "forbidden"),
                    null);
        }
        boolean changed = preferred != null && !ActivityEvent.STATUS_DRAFT.equals(safeText(preferred.getStatus()));
        List<ActivityEvent> updated = updateItemState(request, current -> {
            current.setStatus(ActivityEvent.STATUS_DRAFT);
        }, false, changed ? lifecyclePlan(sourceId, userId, false, "unpublished", "under-review", false, beforeSnapshot) : null);
        if (changed) {
            chatService.updateEventChatOwnerStatus(sourceId, ActivityEvent.STATUS_DRAFT);
            syncStageReminderTasksForSavedEvents(updated, userId);
            updated.forEach(lifecycleWork::deliver);
        }
        eventParticipationTicketService.syncParticipationTicketsForEvent(sourceId);
        userActivityCountersService.refreshEventCountersForDocuments(updated);
        ActivityEvent refreshed = findPreferredEventRecord(sourceId);
        ActivitiesMembersService.OwnerMembersSnapshot afterSnapshot =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, sourceId);
        return withCounterDelta(
                toLifecycleActionResult(sourceId, "unpublish", refreshed, changed, null),
                changed
                        ? eventActivityTransition(
                                beforeState,
                                eventActivityState(refreshed, afterSnapshot, userId),
                                false)
                        : null);
    }

    public EventParticipationActionResultDto restore(EventActionRequestDto request) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        String sourceId = request == null ? null : normalizeId(request.sourceId());
        if (viewer == null || !StringUtils.hasText(sourceId)) {
            return null;
        }
        ActivityEvent preferred = findPreferredEventRecord(sourceId);
        boolean organizerLifecycleRequest = preferred != null && isViewerAdmin(preferred, viewer.userId());
        if (!organizerLifecycleRequest) {
            boolean restored =
                    activitiesMembersService.restoreEventParticipationTree(
                            sourceId,
                            viewer.userId(),
                            viewer.userId());
            ActivityEvent refreshed = findPreferredEventRecord(sourceId);
            ActivitiesMembersService.OwnerMembersSnapshot snapshot =
                    activitiesMembersService.queryOwnerSnapshot("event", sourceId);
            return withCounterDelta(
                    toParticipationRestoreResult(
                            sourceId,
                            viewer.userId(),
                            refreshed,
                            snapshot,
                            restored,
                            restored ? null : "restore-unavailable"),
                    restored
                            ? eventActivityTransition(
                                    UserEventActivityState.trash(),
                                    eventActivityState(refreshed, snapshot, viewer.userId()),
                                    false)
                            : null);
        }
        if (!accessControlService.canCurrentActorRestoreEvent(sourceId)) {
            ActivitiesMembersService.OwnerMembersSnapshot snapshot =
                    activitiesMembersService.queryOwnerSnapshot("event", sourceId);
            return withCounterDelta(
                    toParticipationRestoreResult(
                            sourceId,
                            viewer.userId(),
                            preferred,
                            snapshot,
                            false,
                            "forbidden"),
                    null);
        }
        boolean changed = ActivityEvent.STATUS_TRASHED.equals(safeText(preferred.getStatus()))
                || Boolean.TRUE.equals(preferred.getIsTrashed());
        List<ActivityEvent> updated = updateItemState(request, current -> {
            String restoredStatus = safeText(current.getStatusBeforeSuppression());
            if (!StringUtils.hasText(restoredStatus) || isSuppressedLifecycleStatus(restoredStatus)) {
                restoredStatus = ActivityEvent.STATUS_ACTIVE;
            }
            current.setStatus(restoredStatus);
            current.setStatusBeforeSuppression(null);
            current.setTrashedAtIso(null);
        }, false, lifecyclePlan(sourceId, viewer.userId(), true, null, null, false, null));
        syncStageReminderTasksForSavedEvents(updated, request.userId());
        updated.forEach(lifecycleWork::deliver);
        userActivityCountersService.refreshEventCountersForDocuments(updated);
        ActivityEvent refreshed = findPreferredEventRecord(sourceId);
        ActivitiesMembersService.OwnerMembersSnapshot snapshot =
                activitiesMembersService.queryOwnerSnapshot("event", sourceId);
        return withCounterDelta(
                toParticipationRestoreResult(
                        sourceId,
                        viewer.userId(),
                        refreshed,
                        snapshot,
                        changed,
                        changed ? null : "already-applied"),
                changed
                        ? eventActivityTransition(
                                UserEventActivityState.trash(),
                                eventActivityState(refreshed, snapshot, viewer.userId()),
                                false)
                        : null);
    }

    public void takeOver(EventActionRequestDto request) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        String sourceId = request == null ? null : normalizeId(request.sourceId());
        if (viewer == null || !StringUtils.hasText(sourceId)) {
            return;
        }
        if (!accessControlService.canCurrentActorTakeOverEvent(sourceId)) {
            return;
        }
        List<ActivityEvent> documents = activityEventsRepository.findBySourceId(sourceId).stream()
                .filter(Objects::nonNull)
                .filter(record -> StringUtils.hasText(normalizeId(record.getSourceId())))
                .map(this::cloneDocument)
                .peek(ActivityEvent::normalizeLifecycleState)
                .toList();
        ActivityEvent preferred = computePreferredEventRecords(documents).stream().findFirst().orElse(null);
        if (!isViewerAdmin(preferred, viewer.userId())) {
            return;
        }
        String nowIso = Instant.now().toString();
        List<ActivityEvent> updated = new ArrayList<>();
        for (ActivityEvent document : documents) {
            if (!ActivityEvent.STATUS_UNDER_REVIEW.equals(safeText(document.getStatus()))) {
                continue;
            }
            ActivityEvent next = cloneDocument(document);
            String restoredStatus = safeText(next.getStatusBeforeSuppression());
            if (!StringUtils.hasText(restoredStatus) || isSuppressedLifecycleStatus(restoredStatus)) {
                restoredStatus = ActivityEvent.STATUS_ACTIVE;
            }
            next.setStatus(restoredStatus);
            next.setStatusBeforeSuppression(null);
            next.setTrashedAtIso(null);
            next.setUpdatedDate(nowIso);
            next.setUpdatedUser(viewer.userId());
            next.setAdmins(resolveAdminUserIds(next.getSourceId(), next.getCreatorUserId()));
            next.normalizeLifecycleState();
            if (preferred != null && Objects.equals(preferred.getId(), next.getId()))
                lifecycleWork.prepare(next, viewer.userId(), true, null, null, List.of());
            updated.add(next);
        }
        if (updated.isEmpty()) {
            return;
        }
        updated = activityEventsRepository.saveAll(updated);
        syncStageReminderTasksForSavedEvents(updated, request.userId());
        updated.forEach(lifecycleWork::deliver);
        userActivityCountersService.refreshEventCountersForDocuments(updated);
    }

    public EventStageActionResultDto applyStageAction(EventStageActionRequestDto request) {
        if (request == null) {
            return null;
        }
        ViewerContext viewer = resolveViewer(request.userId());
        String sourceId = normalizeId(request.sourceId());
        String slotSourceId = normalizeId(request.slotSourceId());
        String runtimeOwnerId = StringUtils.hasText(slotSourceId) ? slotSourceId : sourceId;
        StageActionTarget actionTarget = resolveStageActionTarget(request);
        if (viewer == null || !StringUtils.hasText(sourceId) || actionTarget == null) {
            return null;
        }
        if (!accessControlService.canCurrentActorApplyEventStageAction(sourceId)) {
            return null;
        }

        List<ActivityEvent> documents = activityEventsRepository.findBySourceId(sourceId).stream()
                .filter(Objects::nonNull)
                .filter(record -> StringUtils.hasText(normalizeId(record.getSourceId())))
                .map(this::cloneDocument)
                .peek(ActivityEvent::normalizeLifecycleState)
                .toList();
        ActivityEvent preferred = computePreferredEventRecords(documents).stream().findFirst().orElse(null);
        if (preferred == null || !isViewerAdmin(preferred, viewer.userId())) {
            return null;
        }

        List<SubEventItem> preferredSubEvents = StringUtils.hasText(slotSourceId)
                ? stageActionSlotSubEvents(sourceId, slotSourceId, preferred, request)
                : withStageRuntimeStates(sourceId, cloneSubEvents(runtimeStageSequence(preferred)));
        int preferredStageIndex = resolveStageIndex(preferredSubEvents, request.subEventId(), request.subEventIndex());
        if (preferredStageIndex < 0 || preferredStageIndex >= preferredSubEvents.size()) {
            return null;
        }
        SubEventItem preferredStage = preferredSubEvents.get(preferredStageIndex);
        if (!canApplyStageAction(actionTarget.action(), preferredStage, preferredSubEvents, preferredStageIndex)) {
            return toStageActionResult(runtimeOwnerId, preferredStage, preferredStageIndex, actionTarget.action(), preferred.getAutoInviter());
        }
        actionTarget = effectiveStageActionTarget(actionTarget, preferredStage);

        if (StringUtils.hasText(slotSourceId)
                || preferred.getSubEvents() == null || preferred.getSubEvents().isEmpty()) {
            return applyGeneratedSlotStageAction(
                    sourceId,
                    runtimeOwnerId,
                    documents,
                    preferred,
                    preferredSubEvents,
                    preferredStageIndex,
                    actionTarget,
                    viewer.userId());
        }

        String nowIso = Instant.now().toString();
        String stageId = normalizeId(preferredStage.id());
        List<ActivityEvent> updated = new ArrayList<>();
        for (ActivityEvent document : documents) {
            List<SubEventItem> subEvents = cloneSubEvents(document.getSubEvents());
            int stageIndex = resolveStageIndex(subEvents, stageId, preferredStageIndex);
            if (stageIndex < 0 || stageIndex >= subEvents.size()) {
                continue;
            }
            ActivityEvent next = cloneDocument(document);
            List<SubEventItem> nextSubEvents = new ArrayList<>(subEvents);
            nextSubEvents.set(stageIndex, copySubEventWithStageStatus(
                    subEvents.get(stageIndex),
                    actionTarget.nextStatus(),
                    actionTarget.reason(),
                    nowIso,
                    STAGE_STATUS_FINALIZED.equals(actionTarget.nextStatus()) ? nowIso : null,
                    STAGE_STATUS_FINALIZED.equals(actionTarget.nextStatus()) ? viewer.userId() : null));
            next.setSubEvents(nextSubEvents);
            next.refreshTournamentCurrentStage();
            if (STAGE_ACTION_START.equals(actionTarget.action())) {
                next.setAutoInviter(false);
                if (preferredStageIndex == 0) {
                    next.setVisibility("Invitation only");
                }
            }
            next.setUpdatedDate(nowIso);
            next.setUpdatedUser(viewer.userId());
            next.setAdmins(resolveAdminUserIds(next.getSourceId(), next.getCreatorUserId()));
            next.normalizeLifecycleState();
            updated.add(next);
        }

        if (updated.isEmpty()) {
            SubEventItem savedStage = copySubEventWithStageStatus(
                    preferredStage,
                    actionTarget.nextStatus(),
                    actionTarget.reason(),
                    nowIso,
                    STAGE_STATUS_FINALIZED.equals(actionTarget.nextStatus()) ? nowIso : null,
                    STAGE_STATUS_FINALIZED.equals(actionTarget.nextStatus()) ? viewer.userId() : null);
            saveSubEventStageRuntime(sourceId, preferred, savedStage, viewer.userId());
            affinityRecomputeTaskService.enqueueEventChanged(sourceId, viewer.userId());
            return toStageActionResult(
                    sourceId,
                    savedStage,
                    preferredStageIndex,
                    actionTarget.action(),
                    STAGE_ACTION_START.equals(actionTarget.action()) ? Boolean.FALSE : preferred.getAutoInviter());
        }

        List<ActivityEvent> saved = activityEventsRepository.saveAll(updated);
        affinityRecomputeTaskService.enqueueEventChanged(sourceId, viewer.userId());
        syncStageReminderTasksForSavedEvents(saved, viewer.userId());
        boolean startNotificationEnqueuedBeforeRoomNotifications = false;
        if (STAGE_ACTION_START.equals(actionTarget.action())) {
            EventScheduler scheduler = eventSchedulerProvider == null ? null : eventSchedulerProvider.getIfAvailable();
            if (scheduler != null) {
                ActivityEvent notificationEvent = computePreferredEventRecords(saved).stream()
                        .findFirst()
                        .orElse(saved.get(0));
                List<SubEventItem> notificationStages = cloneSubEvents(notificationEvent.getSubEvents());
                int notificationStageIndex = resolveStageIndex(notificationStages, stageId, preferredStageIndex);
                SubEventItem notificationStage = notificationStageIndex >= 0
                        && notificationStageIndex < notificationStages.size()
                        ? notificationStages.get(notificationStageIndex)
                        : preferredStage;
                scheduler.generateTournamentStagePlansForEvents(
                        List.of(sourceId),
                        () -> enqueueTournamentStartedNotification(
                                notificationEvent,
                                notificationStage, sourceId,
                                viewer.userId()));
                startNotificationEnqueuedBeforeRoomNotifications = true;
            }
            List<ActivityEvent> refreshed = activityEventsRepository.findBySourceId(sourceId).stream()
                    .filter(Objects::nonNull)
                    .filter(record -> StringUtils.hasText(normalizeId(record.getSourceId())))
                    .map(this::cloneDocument)
                    .peek(ActivityEvent::normalizeLifecycleState)
                    .toList();
            if (!refreshed.isEmpty()) {
                saved = refreshed;
            }
        }
        ActivityEvent savedPreferred = computePreferredEventRecords(saved).stream().findFirst().orElse(saved.get(0));
        List<SubEventItem> savedSubEvents = cloneSubEvents(savedPreferred.getSubEvents());
        int savedStageIndex = resolveStageIndex(savedSubEvents, stageId, preferredStageIndex);
        SubEventItem savedStage = savedStageIndex >= 0 && savedStageIndex < savedSubEvents.size()
                ? savedSubEvents.get(savedStageIndex)
                : preferredStage;
        boolean finalStage = savedStageIndex >= 0 && savedStageIndex == savedSubEvents.size() - 1;
        TournamentResultSummary resultSummary = resolveTournamentResultSummary(sourceId, savedStage,
                finalStage && STAGE_STATUS_FINALIZED.equals(actionTarget.nextStatus()));
        saveSubEventStageRuntime(sourceId, savedPreferred, savedStage, viewer.userId());
        if (!startNotificationEnqueuedBeforeRoomNotifications) {
            enqueueStageStatusNotifications(savedPreferred, sourceId, savedStage, actionTarget.action(), actionTarget.nextStatus(), viewer.userId(), finalStage, resultSummary);
        }
        postStageChatMessage(savedPreferred, savedStage, actionTarget.action(), actionTarget.nextStatus(), finalStage, resultSummary);
        adminTelemetryService.record("event.stage.action", "events", sourceId, viewer.userId(), 1L, Map.of(
                "action", actionTarget.action(),
                "stageStatus", actionTarget.nextStatus(),
                "stageId", firstNonBlank(stageId, Integer.toString(preferredStageIndex))));
        return toStageActionResult(
                sourceId,
                savedStage,
                savedStageIndex >= 0 ? savedStageIndex : preferredStageIndex,
                actionTarget.action(),
                savedPreferred.getAutoInviter());
    }

    private EventStageActionResultDto applyGeneratedSlotStageAction(
            String parentEventId,
            String slotSourceId,
            List<ActivityEvent> parentDocuments,
            ActivityEvent preferredParent,
            List<SubEventItem> slotStages,
            int stageIndex,
            StageActionTarget actionTarget,
            String actorUserId) {
        String normalizedParentEventId = normalizeId(parentEventId);
        if (normalizedParentEventId == null || slotStages == null || stageIndex < 0 || stageIndex >= slotStages.size()) {
            return null;
        }
        String nowIso = Instant.now().toString();
        SubEventItem savedStage = copySubEventWithStageStatus(
                slotStages.get(stageIndex),
                actionTarget.nextStatus(),
                actionTarget.reason(),
                nowIso,
                STAGE_STATUS_FINALIZED.equals(actionTarget.nextStatus()) ? nowIso : null,
                STAGE_STATUS_FINALIZED.equals(actionTarget.nextStatus()) ? actorUserId : null);

        saveSubEventStageRuntime(slotSourceId, preferredParent, savedStage, actorUserId);

        List<ActivityEvent> savedParentDocuments = parentDocuments == null ? List.of() : parentDocuments;
        ActivityEvent savedPreferredParent = preferredParent;
        boolean startNotificationEnqueuedBeforeRoomNotifications = false;
        if (STAGE_ACTION_START.equals(actionTarget.action())) {
            List<ActivityEvent> updatedParents = new ArrayList<>();
            for (ActivityEvent document : savedParentDocuments) {
                ActivityEvent next = cloneDocument(document);
                next.setAutoInviter(false);
                if (stageIndex == 0 && normalizedParentEventId.equals(normalizeId(slotSourceId))) {
                    next.setVisibility("Invitation only");
                }
                next.setUpdatedDate(nowIso);
                next.setUpdatedUser(actorUserId);
                next.setAdmins(resolveAdminUserIds(next.getSourceId(), next.getCreatorUserId()));
                next.normalizeLifecycleState();
                updatedParents.add(next);
            }
            if (!updatedParents.isEmpty()) {
                savedParentDocuments = activityEventsRepository.saveAll(updatedParents);
                savedPreferredParent = computePreferredEventRecords(savedParentDocuments).stream()
                        .findFirst()
                        .orElse(preferredParent);
                syncStageReminderTasksForSavedEvents(savedParentDocuments, actorUserId);
            }
            EventScheduler scheduler = eventSchedulerProvider == null ? null : eventSchedulerProvider.getIfAvailable();
            if (scheduler != null) {
                ActivityEvent notificationEvent = savedPreferredParent;
                scheduler.generateTournamentStagePlansForEvents(
                        List.of(slotSourceId),
                        () -> enqueueTournamentStartedNotification(
                                notificationEvent,
                                savedStage, slotSourceId,
                                actorUserId));
                startNotificationEnqueuedBeforeRoomNotifications = true;
            }
        }

        boolean finalStage = stageIndex == slotStages.size() - 1;
        TournamentResultSummary resultSummary = resolveTournamentResultSummary(slotSourceId, savedStage,
                finalStage && STAGE_STATUS_FINALIZED.equals(actionTarget.nextStatus()));
        affinityRecomputeTaskService.enqueueEventChanged(parentEventId, actorUserId);
        if (!startNotificationEnqueuedBeforeRoomNotifications) {
            enqueueStageStatusNotifications(savedPreferredParent, slotSourceId, savedStage, actionTarget.action(), actionTarget.nextStatus(), actorUserId, finalStage, resultSummary);
        }
        postStageChatMessage(savedPreferredParent, savedStage, actionTarget.action(), actionTarget.nextStatus(), finalStage, resultSummary);
        adminTelemetryService.record("event.stage.action", "events", parentEventId, actorUserId, 1L, Map.of(
                "action", actionTarget.action(),
                "stageStatus", actionTarget.nextStatus(),
                "stageId", firstNonBlank(normalizeId(savedStage.id()), Integer.toString(stageIndex))));
        return toStageActionResult(
                slotSourceId,
                savedStage,
                stageIndex,
                actionTarget.action(),
                STAGE_ACTION_START.equals(actionTarget.action()) ? Boolean.FALSE : savedPreferredParent.getAutoInviter());
    }

    private List<SubEventItem> stageActionSlotSubEvents(
            String parentEventId,
            String slotSourceId,
            ActivityEvent parent,
            EventStageActionRequestDto request) {
        ActivityEvent slotRecord = loadEventDocumentsBySourceIds(List.of(slotSourceId)).stream()
                .filter(this::isGeneratedSlotRecord)
                .findFirst()
                .orElse(null);
        if (slotRecord != null && (!parentEventId.equals(normalizeId(slotRecord.getParentEventId()))
                || !Objects.equals(parent.getWorkspaceGroupId(), slotRecord.getWorkspaceGroupId()))) {
            return List.of();
        }
        List<SubEventItem> materializedStages = cloneSubEvents(slotRecord == null ? null : slotRecord.getSubEvents());
        if (!materializedStages.isEmpty()) {
            return withStageRuntimeStates(slotSourceId, materializedStages);
        }
        if (slotRecord != null && activityEventSubEventsMapper != null) {
            EventSubEventsSlotDto slot = activityEventSubEventsMapper.toSlotDtos(parentEventId, slotRecord, null).stream()
                    .findFirst()
                    .orElse(null);
            if (slot != null) {
                return withStageRuntimeStates(slotSourceId, SubEventItemMapper.toRecordList(slot.subEventItems()));
            }
        }
        if (parent == null || activityEventSubEventsMapper == null) {
            return List.of();
        }
        String slotDate = generatedSlotDateFromSourceId(parentEventId, slotSourceId);
        List<EventSubEventsQueryDto> queries = StringUtils.hasText(slotDate)
                ? List.of(
                        new EventSubEventsQueryDto(request.userId(), parentEventId, "upcoming", "day", slotDate, slotDate, slotDate, false),
                        new EventSubEventsQueryDto(request.userId(), parentEventId, "past", "day", slotDate, slotDate, slotDate, false))
                : List.of(
                        new EventSubEventsQueryDto(request.userId(), parentEventId, "upcoming", "day", null, null, null, false),
                        new EventSubEventsQueryDto(request.userId(), parentEventId, "past", "day", null, null, null, false));
        for (EventSubEventsQueryDto query : queries) {
            EventSubEventsSlotDto slot = activityEventSubEventsMapper.toSlotDtos(parentEventId, parent, query).stream()
                    .filter(candidate -> slotSourceId.equals(normalizeId(candidate == null ? null : candidate.slotSourceId()))
                            || slotSourceId.equals(normalizeId(candidate == null ? null : candidate.id())))
                    .findFirst()
                    .orElse(null);
            if (slot != null) {
                return withStageRuntimeStates(slotSourceId, SubEventItemMapper.toRecordList(slot.subEventItems()));
            }
        }
        return List.of();
    }

    private List<SubEventItem> withStageRuntimeStates(String ownerId, List<SubEventItem> stages) {
        String normalizedOwnerId = normalizeId(ownerId);
        if (!StringUtils.hasText(normalizedOwnerId) || stages == null || stages.isEmpty()) {
            return stages == null ? List.of() : stages;
        }
        Map<String, ActivitySubEventStageRuntimeStateDto> runtimeByStageId = new LinkedHashMap<>();
        for (ActivitySubEventStageRuntime record : activitySubEventStageRuntimeRepository
                .findByOwnerIdIn(List.of(normalizedOwnerId))) {
            ActivitySubEventStageRuntimeStateDto runtime = activitySubEventStageRuntimeMapper.toDto(record);
            if (runtime != null) runtimeByStageId.put(normalizeId(runtime.subEventId()), runtime);
        }
        List<SubEventItem> updated = new ArrayList<>();
        for (SubEventItem stage : stages) {
            if (stage == null) { updated.add(stage); continue; }
            String subEventId = normalizeId(stage.id());
            if (!StringUtils.hasText(subEventId)) {
                updated.add(stage);
                continue;
            }
            ActivitySubEventStageRuntimeStateDto runtime = runtimeByStageId.get(subEventId);
            if (runtime == null) {
                updated.add(stage);
                continue;
            }
            updated.add(copySubEventWithStageStatus(
                    stage,
                    firstNonBlank(runtime.stageStatus(), stage.stageStatus()),
                    firstNonBlank(runtime.stageStatusReason(), stage.stageStatusReason()),
                    firstNonBlank(runtime.stageStatusUpdatedAt(), stage.stageStatusUpdatedAt()),
                    firstNonBlank(runtime.stageFinalizedAt(), stage.stageFinalizedAt()),
                    firstNonBlank(runtime.stageFinalizedByUserId(), stage.stageFinalizedByUserId()),
                    runtime.stageResultRevision() == null
                            ? stage.stageResultRevision()
                            : runtime.stageResultRevision()));
        }
        return updated;
    }

    private String generatedSlotDateFromSourceId(String parentEventId, String slotSourceId) {
        String normalizedParentEventId = normalizeId(parentEventId);
        if (normalizedParentEventId == null) return null;
        String prefix = normalizedParentEventId + ":slot:";
        String normalizedSlotSourceId = normalizeId(slotSourceId);
        if (normalizedSlotSourceId == null || !normalizedSlotSourceId.startsWith(prefix)) {
            return null;
        }
        String tail = normalizedSlotSourceId.substring(prefix.length());
        int dateStart = tail.indexOf(':');
        if (dateStart < 0 || dateStart + 1 >= tail.length()) {
            return null;
        }
        try {
            return Instant.parse(tail.substring(dateStart + 1)).atOffset(ZoneOffset.UTC).toLocalDate().toString();
        } catch (DateTimeParseException ignored) {
            return null;
        }
    }

    private void saveSubEventStageRuntime(String ownerId, ActivityEvent event, SubEventItem stage, String actorUserId) {
        String normalizedOwnerId = normalizeId(ownerId);
        String normalizedSubEventId = normalizeId(stage == null ? null : stage.id());
        if (stage == null || !StringUtils.hasText(normalizedOwnerId) || !StringUtils.hasText(normalizedSubEventId)) {
            return;
        }
        ActivitySubEventStageRuntime existing = activitySubEventStageRuntimeRepository
                .findByOwnerIdAndSubEventId(normalizedOwnerId, normalizedSubEventId)
                .orElse(null);
        int autoGroupsCount = autoTournamentGroupCount(event, stage);
        ActivitySubEventStageRuntime next = activitySubEventStageRuntimeMapper.toRecord(
                new ActivitySubEventStageRuntimeStateDto(
                        normalizedOwnerId,
                        normalizedSubEventId,
                        stage.stageStatus(),
                        stage.stageStatusReason(),
                        stage.stageStatusUpdatedAt(),
                        stage.stageFinalizedAt(),
                        stage.stageFinalizedByUserId(),
                        stage.stageResultRevision(),
                        autoGroupsCount,
                        null),
                existing,
                actorUserId);
        if (next != null) {
            next.setGroupsCount(tournamentGroupCountForRuntime(event, stage, next.getId()));
            activitySubEventStageRuntimeRepository.save(next);
        }
    }

    private int tournamentGroupCountForRuntime(
            ActivityEvent event,
            SubEventItem stage,
            String runtimeRecordId) {
        String normalizedRuntimeRecordId = normalizeId(runtimeRecordId);
        List<ActivitySubEventGroup> manualGroups = StringUtils.hasText(normalizedRuntimeRecordId)
                ? activitySubEventGroupsRepository
                        .findByOwnerIdAndStatusNot(normalizedRuntimeRecordId, RUNTIME_STATUS_DELETED)
                : List.of();
        List<String> manualGroupIds = (manualGroups == null ? List.<ActivitySubEventGroup>of() : manualGroups)
                .stream()
                .map(group -> normalizeId(group == null ? null : group.getGroupId()))
                .filter(StringUtils::hasText)
                .toList();
        return tournamentGroupCount(event, stage, manualGroupIds);
    }

    private int tournamentGroupCount(
            ActivityEvent event,
            SubEventItem stage,
            Collection<String> manualGroupIds) {
        LinkedHashSet<String> groupIds = new LinkedHashSet<>();
        String normalizedStageId = normalizeId(stage == null ? null : stage.id());
        int autoGroupsCount = autoTournamentGroupCount(event, stage);
        for (int index = 0; index < autoGroupsCount; index += 1) {
            groupIds.add(normalizedStageId + ":group:" + (index + 1));
        }
        for (String manualGroupId : manualGroupIds == null ? List.<String>of() : manualGroupIds) {
            String normalizedGroupId = normalizeId(manualGroupId);
            if (StringUtils.hasText(normalizedGroupId)) {
                groupIds.add(normalizedGroupId);
            }
        }
        return groupIds.size();
    }

    public EventParticipationActionResultDto requestJoin(EventActionRequestDto request) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        String sourceId = request == null ? null : normalizeId(request.sourceId());
        String slotSourceId = request == null ? null : normalizeId(request.slotSourceId());
        if (viewer == null || !StringUtils.hasText(sourceId)) {
            return null;
        }
        final String requestedSourceId = Objects.requireNonNull(sourceId);

        ActivityEvent preferred = findPreferredEventRecord(requestedSourceId);
        if (preferred == null) {
            return null;
        }
        if (StringUtils.hasText(preferred.getCancelledAtIso())) {
            throw new org.springframework.web.server.ResponseStatusException(
                    org.springframework.http.HttpStatus.CONFLICT, "This event has been cancelled.");
        }
        if (viewer.userId().equals(normalizeId(preferred.getCreatorUserId()))) {
            return withCounterDelta(
                    toParticipationActionResult(sourceId, slotSourceId, "unchanged", null, preferred, null, request),
                    null);
        }
        if (!accessControlService.canCurrentActorJoinEvent(viewer.userId(), sourceId)) {
            return withCounterDelta(
                    toParticipationActionResult(sourceId, slotSourceId, "unchanged", null, preferred, null, request),
                    null);
        }
        ActivitiesMembersService.OwnerMembersSnapshot beforeSnapshot =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, sourceId);
        UserEventActivityState beforeState = eventActivityState(preferred, beforeSnapshot, viewer.userId());
        boolean alreadyAccepted = isAcceptedMember(beforeSnapshot, viewer.userId());
        if (!alreadyAccepted && activitiesMembersService.isTournamentAdmissionLocked(preferred)) {
            return withCounterDelta(
                    toParticipationActionResult(
                            sourceId,
                            slotSourceId,
                            "unchanged",
                            null,
                            preferred,
                            beforeSnapshot,
                            request,
                            "tournament-registration-closed"),
                    null);
        }
        boolean checkoutBasketUpdateRequested = isPendingCheckoutBasketUpdateRequest(request, viewer.userId(), requestedSourceId);
        boolean paymentAwaitingMember = beforeSnapshot.members().stream().anyMatch(member ->
                viewer.userId().equals(member.getUserId()) && "pending".equals(member.getStatus())
                        && "payment".equals(member.getRequestKind()));
        if (paymentAwaitingMember) {
            var priorBasket = eventCheckoutBasketService.loadBasketByEvent(viewer.userId(), sourceId);
            paymentAwaitingMember = priorBasket != null && StringUtils.hasText(priorBasket.expiresAtIso())
                    && Instant.parse(priorBasket.expiresAtIso()).isAfter(Instant.now());
        }
        syncCheckoutBasketForJoin(request);
        boolean acceptingInvitation = activitiesMembersService.hasPendingInvitation(sourceId, viewer.userId());
        // Accepting an organizer invitation precedes payment. Its stored acceptance
        // remains valid when checkout changes the pending request from invite to join.
        boolean acceptedOrganizerInvitation = beforeSnapshot.members().stream().anyMatch(member ->
                viewer.userId().equals(member.getUserId()) && "pending".equals(member.getStatus())
                        && Boolean.TRUE.equals(member.getEventVipInvitation())
                        && StringUtils.hasText(member.getEventVipAcceptedAtIso())
                        && beforeSnapshot.hasAcceptedAdminRole(member.getInvitedByUserId()));
        boolean approvalRequested = !paymentAwaitingMember && !acceptedOrganizerInvitation && (acceptingInvitation
                ? activitiesMembersService.pendingInvitationRequiresAdminApproval(sourceId, viewer.userId())
                : isApprovalRequested(request)
                        || (Boolean.TRUE.equals(preferred.getApprovalRequired()) && !alreadyAccepted));
        boolean waitingList = isWaitlistRequested(request) || isRecordFull(preferred);
        boolean accepted = !waitingList && !approvalRequested && isConfirmedBooking(request, preferred);

        if (StringUtils.hasText(slotSourceId)) {
            final String requestedSlotSourceId = Objects.requireNonNull(slotSourceId);
            ActivityEvent slotRecord = findActiveGeneratedSlotRecord(requestedSlotSourceId);
            if (slotRecord != null) {
                waitingList = waitingList || isRecordFull(slotRecord);
                accepted = !waitingList && !approvalRequested && isConfirmedBooking(request, preferred);
                ActivitiesMembersService.OwnerMembersSnapshot sourceSnapshot =
                        activitiesMembersService.requestJoin(
                                sourceId,
                                viewer.user(),
                                preferred,
                                accepted,
                                waitingList,
                                approvalRequested);
                ActivitiesMembersService.OwnerMembersSnapshot slotSnapshot =
                        activitiesMembersService.requestJoin(slotSourceId, viewer.user(), slotRecord, accepted, waitingList, approvalRequested);
                boolean joinedSlot = isAcceptedMember(slotSnapshot, viewer.userId());
                if (joinedSlot) {
                    markAcceptedCheckoutBasketSucceeded(viewer.userId(), sourceId);
                    recordJoinPayment(
                            request,
                            viewer.userId(),
                            sourceId,
                            slotSourceId,
                            slotRecord.getStartAtIso(),
                            slotRecord.getEndAtIso(),
                            preferred);
                } else if (checkoutBasketUpdateRequested) {
                    enqueueCheckoutBasketUpdatedNotification(preferred, viewer.user(), pendingReasonForAction(waitingList, approvalRequested));
                }
                ActivityEvent refreshedSlotRecord = findActiveGeneratedSlotRecord(requestedSlotSourceId);
                if (refreshedSlotRecord == null) {
                    refreshedSlotRecord = slotRecord;
                }
                eventSlotReadModelService.refreshForChangedSourceIds(List.of(sourceId));
                ActivityEvent refreshedSource = findPreferredEventRecord(sourceId);
                return withCounterDelta(
                        withFull(
                                toParticipationActionResult(
                                        sourceId,
                                        slotSourceId,
                                        joinedSlot ? "accepted" : "pending",
                                        joinedSlot ? null : pendingReasonForAction(waitingList, approvalRequested),
                                        refreshedSlotRecord,
                                        slotSnapshot,
                                        request),
                                isRecordFull(refreshedSource == null ? preferred : refreshedSource)),
                        sourceSnapshot != null && sourceSnapshot.mutationApplied()
                                ? eventActivityTransition(
                                        beforeState,
                                        eventActivityState(
                                                refreshedSource == null ? preferred : refreshedSource,
                                                sourceSnapshot,
                                                viewer.userId()),
                                        false)
                                : null);
            }
        }

        ActivitiesMembersService.OwnerMembersSnapshot snapshot =
                activitiesMembersService.requestJoin(sourceId, viewer.user(), preferred, accepted, waitingList, approvalRequested);
        boolean joined = isAcceptedMember(snapshot, viewer.userId());
        if (joined) {
            markAcceptedCheckoutBasketSucceeded(viewer.userId(), sourceId);
            recordJoinPayment(
                    request,
                    viewer.userId(),
                    sourceId,
                    null,
                    preferred.getStartAtIso(),
                    preferred.getEndAtIso(),
                    preferred);
        } else if (checkoutBasketUpdateRequested) {
            enqueueCheckoutBasketUpdatedNotification(preferred, viewer.user(), pendingReasonForAction(waitingList, approvalRequested));
        }
        ActivityEvent refreshed = findPreferredEventRecord(sourceId);
        return withCounterDelta(
                toParticipationActionResult(
                        sourceId,
                        null,
                        joined ? "accepted" : "pending",
                        joined ? null : pendingReasonForAction(waitingList, approvalRequested),
                        refreshed == null ? preferred : refreshed,
                        snapshot,
                        request),
                snapshot != null && snapshot.mutationApplied()
                        ? eventActivityTransition(
                                beforeState,
                                eventActivityState(
                                        refreshed == null ? preferred : refreshed,
                                        snapshot,
                                        viewer.userId()),
                                false)
                        : null);
    }

    private void markAcceptedCheckoutBasketSucceeded(String userId, String sourceId) {
        eventCheckoutBasketService.finalizeAcceptedReservation(userId, sourceId);
    }

    public EventParticipationActionResultDto payEventCheckout(EventCheckoutStateChangeRequestDto request, String provider) {
        if (request == null) {
            return null;
        }
        EventCheckoutBasketDto basket = saveSubmittedPaymentBasket(request);
        if (basket == null) {
            basket = eventCheckoutBasketService.loadBasketByEvent(request.userId(), request.sourceId());
        }
        if (basket == null || basket.items() == null || basket.items().isEmpty()) {
            return null;
        }
        String slotSourceId = firstNonBlank(basket.slotSourceId(), request.slotSourceId(), null);
        String paymentMembershipSourceId = firstNonBlank(slotSourceId, request.sourceId(), null);
        ActivitiesMembersService.OwnerMembersSnapshot acceptedBeforePaymentSnapshot =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, normalizeId(paymentMembershipSourceId));
        boolean acceptedBeforePayment = isAcceptedMember(acceptedBeforePaymentSnapshot, request.userId());
        ActivityEvent paymentRecord = StringUtils.hasText(slotSourceId)
                ? findActiveGeneratedSlotRecord(slotSourceId)
                : findPreferredEventRecord(request.sourceId());
        if (!paymentService.hasJoinedEventJoin(request.userId(), paymentMembershipSourceId)
                && isRecordFull(paymentRecord)) {
            eventCheckoutBasketService.updateBasketState(new EventCheckoutStateChangeRequestDto(
                    request.userId(),
                    request.sourceId(),
                    slotSourceId,
                    "waiting",
                    null,
                    "waitlist",
                    null));
            return withCounterDelta(
                    toParticipationActionResult(
                            request.sourceId(),
                            slotSourceId,
                            "pending",
                            "waitlist",
                            paymentRecord == null ? findPreferredEventRecord(request.sourceId()) : paymentRecord,
                            acceptedBeforePaymentSnapshot,
                            null),
                    null);
        }
        EventCheckoutRequestDto paymentRequest = checkoutRequestFromBasket(request, basket);
        EventCheckoutSessionDto session = paymentService.payCheckout(
                paymentRequest,
                provider,
                request.checkoutSessionId());
        if (session != null
                && "gateway".equals(safeText(session.mode()))
                && !Set.of("authorized", "captured", "approved").contains(safeText(session.status()))) {
            eventCheckoutBasketService.updateBasketState(new EventCheckoutStateChangeRequestDto(
                    request.userId(),
                    request.sourceId(),
                    slotSourceId,
                    "pay",
                    "pending",
                    null,
                    session.id()));
            EventParticipationActionResultDto pending = toParticipationActionResult(
                    request.sourceId(),
                    slotSourceId,
                    "payment_pending",
                    null,
                    paymentRecord == null ? findPreferredEventRecord(request.sourceId()) : paymentRecord,
                    acceptedBeforePaymentSnapshot,
                    null);
            return new EventParticipationActionResultDto(
                    pending.sourceId(),
                    pending.slotSourceId(),
                    pending.action(),
                    pending.membershipStatus(),
                    pending.pendingReason(),
                    pending.acceptedMembers(),
                    pending.pendingMembers(),
                    pending.capacityTotal(),
                    pending.full(),
                    session.id(),
                    false,
                    "payment_authorization_pending",
                    null,
                    session.status(),
                    session.paymentUrl());
        }
        EventActionRequestDto joinRequest = new EventActionRequestDto(
                request.userId(),
                request.sourceId(),
                slotSourceId,
                basket.items().stream()
                        .map(item -> normalizeId(item.subEventId()))
                        .filter(StringUtils::hasText)
                        .distinct()
                        .toList(),
                List.of(),
                List.of(),
                session == null ? null : session.id(),
                Boolean.TRUE,
                null,
                null,
                null,
                null,
                null,
                null,
                null,
                basket.appliedPromoCodes());
        try {
            EventParticipationActionResultDto result = acceptedBeforePayment
                    ? toParticipationActionResult(
                            request.sourceId(),
                            slotSourceId,
                            "accepted",
                            null,
                            paymentRecord == null ? findPreferredEventRecord(request.sourceId()) : paymentRecord,
                            acceptedBeforePaymentSnapshot,
                            joinRequest)
                    : requestJoin(joinRequest);
            if (result == null || !"accepted".equals(safeText(result.membershipStatus()))) {
                eventCheckoutBasketService.updateBasketState(new EventCheckoutStateChangeRequestDto(
                        request.userId(),
                        request.sourceId(),
                        slotSourceId,
                        "approval".equals(safeText(result == null ? null : result.pendingReason()))
                                ? "approval-pending"
                                : "waitlist".equals(safeText(result == null ? null : result.pendingReason()))
                                        ? "waiting"
                                        : "confirmed",
                        null,
                        result == null ? null : result.pendingReason(),
                        session == null ? null : session.id()));
                return result;
            }
            eventCheckoutBasketService.updateBasketState(new EventCheckoutStateChangeRequestDto(
                    request.userId(),
                    request.sourceId(),
                    slotSourceId,
                    "pay",
                    "succeeded",
                    null,
                    session == null ? null : session.id()));
            return result;
        } catch (com.raxim.myscoutee.domain.payments.api.CheckoutOutcomeUnknown unknown) {
            // The owner may have committed. Leave its existing state for reconciliation/redelivery.
            throw unknown;
        } catch (RuntimeException exception) {
            eventCheckoutBasketService.updateBasketState(new EventCheckoutStateChangeRequestDto(
                    request.userId(),
                    request.sourceId(),
                    slotSourceId,
                    "pay",
                    "failed",
                    null,
                    session == null ? null : session.id()));
            throw exception;
        }
    }

    public EventParticipationActionResultDto finalizeAuthorizedPayment(com.raxim.myscoutee.domain.payments.api.PaymentFulfillment payment) {
        if (payment == null || !StringUtils.hasText(payment.getCheckoutSessionId())) {
            return null;
        }
        List<EventCheckoutAssetSelectionDto> assetSelections = payment.getBasketItems() == null
                ? List.of()
                : payment.getBasketItems().stream()
                        .filter(Objects::nonNull)
                        .filter(item -> StringUtils.hasText(item.subEventId()) && StringUtils.hasText(item.resourceType()))
                        .map(item -> new EventCheckoutAssetSelectionDto(item.subEventId(), item.resourceType()))
                        .distinct()
                        .toList();
        EventParticipationActionResultDto result = requestJoin(new EventActionRequestDto(
                payment.getUserId(),
                payment.getSourceId(),
                payment.getSlotSourceId(),
                payment.getOptionalSubEventIds(),
                assetSelections,
                payment.getAcceptedPolicyIds(),
                payment.getCheckoutSessionId(),
                Boolean.TRUE,
                null,
                "pay",
                payment.getBasketItems(),
                payment.getPricingSummaryRows(),
                payment.getLineItems(),
                payment.getAmount(),
                payment.getCurrency(),
                payment.getAppliedPromoCodes()));
        if (result != null && "accepted".equals(result.membershipStatus())) {
            // The saved payment can contain pre-payment basket items without a session.
            // Complete the callback's basket using the verified payment session, just as
            // the synchronous checkout path does after membership acceptance.
            eventCheckoutBasketService.updateBasketState(new EventCheckoutStateChangeRequestDto(
                    payment.getUserId(), payment.getSourceId(), payment.getSlotSourceId(),
                    "pay", "succeeded", null, payment.getCheckoutSessionId()));
        }
        return result;
    }

    private EventCheckoutBasketDto saveSubmittedPaymentBasket(EventCheckoutStateChangeRequestDto request) {
        EventCheckoutRequestDto checkout = request == null ? null : request.checkoutRequest();
        if (checkout == null || checkout.basketItems() == null || checkout.basketItems().isEmpty()) {
            return null;
        }
        return eventCheckoutBasketService.saveBasket(new EventCheckoutRequestDto(
                request.userId(),
                request.sourceId(),
                firstNonBlank(checkout.slotSourceId(), request.slotSourceId(), null),
                checkout.optionalSubEventIds(),
                checkout.assetSelections(),
                checkout.acceptedPolicyIds(),
                checkout.basketItems(),
                checkout.pricingSummaryRows(),
                "confirmed",
                checkout.lineItems(),
                checkout.totalAmount(),
                checkout.currency(),
                null,
                checkout.appliedPromoCodes()));
    }

    private void syncCheckoutBasketForJoin(EventActionRequestDto request) {
        String checkoutState = safeText(request == null ? null : request.checkoutState());
        if (request == null || !StringUtils.hasText(checkoutState)) {
            return;
        }
        String pendingReason = pendingReasonForCheckoutState(checkoutState, request.pendingReason());
        String userId = normalizeId(request.userId());
        String sourceId = normalizeId(request.sourceId());
        if (!StringUtils.hasText(userId) || !StringUtils.hasText(sourceId)) {
            return;
        }
        List<EventCheckoutBasketItemDto> basketItems = request.basketItems() == null
                ? List.of()
                : request.basketItems().stream().filter(Objects::nonNull).toList();
        if (!basketItems.isEmpty()) {
            EventCheckoutRequestDto submittedCheckout = new EventCheckoutRequestDto(
                    userId,
                    sourceId,
                    request.slotSourceId(),
                    request.optionalSubEventIds(),
                    request.assetSelections(),
                    request.acceptedPolicyIds(),
                    basketItems,
                    request.pricingSummaryRows(),
                    checkoutState,
                    request.lineItems(),
                    request.totalAmount(),
                    request.currency(),
                    pendingReason,
                    request.appliedPromoCodes());
            eventCheckoutBasketService.saveBasket(eventCheckoutPricingService.reprice(submittedCheckout));
            return;
        }
        eventCheckoutBasketService.updateBasketState(new EventCheckoutStateChangeRequestDto(
                userId,
                sourceId,
                request.slotSourceId(),
                checkoutState,
                null,
                pendingReason,
                request.paymentSessionId()));
    }

    private boolean isPendingCheckoutBasketUpdateRequest(
            EventActionRequestDto request,
            String userId,
            String sourceId) {
        String normalizedUserId = normalizeId(userId);
        String normalizedSourceId = normalizeId(sourceId);
        if (request == null || !StringUtils.hasText(normalizedUserId) || !StringUtils.hasText(normalizedSourceId)) {
            return false;
        }
        String checkoutState = safeText(request.checkoutState());
        if (!"waiting".equals(checkoutState) && !"approval-pending".equals(checkoutState)) {
            return false;
        }
        if (request.basketItems() == null || request.basketItems().isEmpty()) {
            return false;
        }
        ActivitiesMembersService.OwnerMembersSnapshot snapshot =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, normalizedSourceId);
        return snapshot != null
                && (snapshot.pendingMemberUserIds().contains(normalizedUserId)
                        || snapshot.hasPendingRequest(normalizedUserId));
    }

    private void enqueueCheckoutBasketUpdatedNotification(
            ActivityEvent event,
            DiscoveryProfile member,
            String pendingReason) {
        if (notificationOutboxService == null || event == null || member == null) {
            return;
        }
        String eventId = normalizeId(event.getSourceId());
        String memberUserId = normalizeId(member.getUserId());
        if (!StringUtils.hasText(eventId) || !StringUtils.hasText(memberUserId)) {
            return;
        }
        List<String> adminUserIds = resolveAdminUserIds(eventId, event.getCreatorUserId()).stream()
                .filter(userId -> !memberUserId.equals(normalizeId(userId)))
                .toList();
        if (adminUserIds.isEmpty()) {
            return;
        }
        boolean waitlist = "waitlist".equals(safeText(pendingReason));
        String eventTitle = firstNonBlank(event.getTitle(), "event");
        String memberName = firstNonBlank(member.getName(), memberUserId, "A member");
        String title = waitlist ? "Waitlist basket updated" : "Booking update needs re-approval";
        String body = waitlist
                ? memberName + " updated the waiting-list basket for " + eventTitle + ". Review the new selection."
                : memberName + " updated the checkout basket for " + eventTitle + ". Please re-approve the request.";
        Map<String, String> payload = new LinkedHashMap<>();
        payload.put("eventId", eventId);
        payload.put("eventTitle", safeText(event.getTitle()));
        payload.put("memberUserId", memberUserId);
        payload.put("memberName", memberName);
        payload.put("pendingReason", safeText(pendingReason));
        payload.put("checkoutAction", "basket-update");
        payload.put("updatedAt", Instant.now().toString());
        notificationOutboxService.enqueue(new NotificationIntent(
                "event-checkout-basket-updated",
                "event",
                eventId,
                "event-admins",
                adminUserIds,
                title,
                body,
                "/game",
                firstNonBlank(event.getImageUrl(), "/assets/logo/heart.webp"),
                "/assets/logo/heart.webp",
                "event-checkout-basket-updated-" + eventId + "-" + memberUserId,
                payload,
                memberUserId));
    }

    private EventCheckoutRequestDto checkoutRequestFromBasket(
            EventCheckoutStateChangeRequestDto request,
            EventCheckoutBasketDto basket) {
        return new EventCheckoutRequestDto(
                request.userId(),
                request.sourceId(),
                firstNonBlank(basket.slotSourceId(), request.slotSourceId(), null),
                basket.items().stream()
                        .map(item -> normalizeId(item.subEventId()))
                        .filter(StringUtils::hasText)
                        .distinct()
                        .toList(),
                List.of(),
                List.of(),
                basket.items(),
                basket.pricingSummaryRows(),
                "pay",
                basket.lineItems(),
                basket.totalAmount(),
                basket.currency(),
                null,
                basket.appliedPromoCodes(),
                request.checkoutRequest() == null
                        ? null
                        : request.checkoutRequest().paymentMethodId());
    }

    private EventParticipationActionResultDto toParticipationActionResult(
            String sourceId,
            String slotSourceId,
            String membershipStatus,
            String pendingReason,
            ActivityEvent record,
            ActivitiesMembersService.OwnerMembersSnapshot snapshot,
            EventActionRequestDto request) {
        return toParticipationActionResult(
                sourceId,
                slotSourceId,
                membershipStatus,
                pendingReason,
                record,
                snapshot,
                request,
                null);
    }

    private EventParticipationActionResultDto toParticipationActionResult(
            String sourceId,
            String slotSourceId,
            String membershipStatus,
            String pendingReason,
            ActivityEvent record,
            ActivitiesMembersService.OwnerMembersSnapshot snapshot,
            EventActionRequestDto request,
            String reason) {
        ActivitiesMembersService.OwnerMembersSnapshot resolvedSnapshot = snapshot == null
                ? resolveSnapshot(normalizeId(record == null ? sourceId : record.getSourceId()))
                : snapshot;
        int acceptedMembers = resolvedSnapshot == null
                ? normalizeCount(record == null ? null : record.getAcceptedMembers())
                : resolvedSnapshot.acceptedMembers();
        int pendingMembers = resolvedSnapshot == null
                ? normalizeCount(record == null ? null : record.getPendingMembers())
                : resolvedSnapshot.pendingMembers();
        int capacityTotal = resolvedSnapshot == null || resolvedSnapshot.capacityTotal() == null
                ? normalizeCount(record == null ? null : record.getCapacityTotal())
                : Math.max(0, resolvedSnapshot.capacityTotal());
        return new EventParticipationActionResultDto(
                normalizeId(sourceId),
                StringUtils.hasText(slotSourceId) ? normalizeId(slotSourceId) : null,
                "join",
                safeText(membershipStatus),
                pendingReasonForDto(pendingReason),
                acceptedMembers,
                pendingMembers,
                Math.max(acceptedMembers, capacityTotal),
                resolveFullForActionResult(record, acceptedMembers, capacityTotal),
                normalizeId(request == null ? null : request.paymentSessionId()),
                resolvedSnapshot != null && resolvedSnapshot.mutationApplied(),
                reason);
    }

    private EventParticipationActionResultDto toParticipationLeaveResult(
            String sourceId,
            String slotSourceId,
            ActivityEvent record,
            ActivitiesMembersService.OwnerMembersSnapshot snapshot,
            EventActionRequestDto request,
            boolean membershipChanged,
            String reason) {
        int acceptedMembers = snapshot == null
                ? normalizeCount(record == null ? null : record.getAcceptedMembers())
                : snapshot.acceptedMembers();
        int pendingMembers = snapshot == null
                ? normalizeCount(record == null ? null : record.getPendingMembers())
                : snapshot.pendingMembers();
        int capacityTotal = snapshot == null || snapshot.capacityTotal() == null
                ? normalizeCount(record == null ? null : record.getCapacityTotal())
                : Math.max(0, snapshot.capacityTotal());
        return new EventParticipationActionResultDto(
                normalizeId(sourceId),
                StringUtils.hasText(slotSourceId) ? normalizeId(slotSourceId) : null,
                "leave",
                membershipChanged || "already-applied".equals(reason) ? "trashed" : "unchanged",
                null,
                acceptedMembers,
                pendingMembers,
                Math.max(acceptedMembers, capacityTotal),
                resolveFullForActionResult(record, acceptedMembers, capacityTotal),
                normalizeId(firstNonBlank(
                        request == null ? null : request.checkoutSessionId(),
                        request == null ? null : request.paymentSessionId(),
                        null)),
                membershipChanged,
                reason);
    }

    private EventParticipationActionResultDto toParticipationRestoreResult(
            String sourceId,
            String restoredUserId,
            ActivityEvent record,
            ActivitiesMembersService.OwnerMembersSnapshot snapshot,
            boolean restored,
            String reason) {
        int acceptedMembers = snapshot == null
                ? normalizeCount(record == null ? null : record.getAcceptedMembers())
                : snapshot.acceptedMembers();
        int pendingMembers = snapshot == null
                ? normalizeCount(record == null ? null : record.getPendingMembers())
                : snapshot.pendingMembers();
        int capacityTotal = snapshot == null || snapshot.capacityTotal() == null
                ? normalizeCount(record == null ? null : record.getCapacityTotal())
                : Math.max(0, snapshot.capacityTotal());
        String normalizedRestoredUserId = normalizeId(restoredUserId);
        String membershipStatus = "unchanged";
        if (restored) {
            if (snapshot != null && snapshot.acceptedMemberUserIds().contains(normalizedRestoredUserId)) {
                membershipStatus = "accepted";
            } else if (snapshot != null && snapshot.pendingMemberUserIds().contains(normalizedRestoredUserId)) {
                membershipStatus = "pending";
            } else if (snapshot != null && snapshot.invitedMemberUserIds().contains(normalizedRestoredUserId)) {
                membershipStatus = "invited";
            } else {
                membershipStatus = "restored";
            }
        }
        return new EventParticipationActionResultDto(
                normalizeId(sourceId),
                null,
                "restore",
                membershipStatus,
                null,
                acceptedMembers,
                pendingMembers,
                Math.max(acceptedMembers, capacityTotal),
                resolveFullForActionResult(record, acceptedMembers, capacityTotal),
                null,
                restored,
                reason);
    }

    private EventParticipationActionResultDto toLifecycleActionResult(
            String sourceId,
            String action,
            ActivityEvent record,
            boolean changed,
            String reason) {
        ActivitiesMembersService.OwnerMembersSnapshot snapshot = resolveSnapshot(normalizeId(sourceId));
        int acceptedMembers = snapshot == null
                ? normalizeCount(record == null ? null : record.getAcceptedMembers())
                : snapshot.acceptedMembers();
        int pendingMembers = snapshot == null
                ? normalizeCount(record == null ? null : record.getPendingMembers())
                : snapshot.pendingMembers();
        int capacityTotal = snapshot == null || snapshot.capacityTotal() == null
                ? normalizeCount(record == null ? null : record.getCapacityTotal())
                : Math.max(0, snapshot.capacityTotal());
        return new EventParticipationActionResultDto(
                normalizeId(sourceId),
                null,
                safeText(action),
                record == null ? "unchanged" : safeText(record.getStatus()).toLowerCase(Locale.US),
                null,
                acceptedMembers,
                pendingMembers,
                Math.max(acceptedMembers, capacityTotal),
                resolveFullForActionResult(record, acceptedMembers, capacityTotal),
                null,
                changed,
                reason);
    }

    private EventParticipationActionResultDto withCounterDelta(
            EventParticipationActionResultDto result,
            UserActivityCounterDeltaDto counterDelta) {
        if (result == null) {
            return null;
        }
        return new EventParticipationActionResultDto(
                result.sourceId(),
                result.slotSourceId(),
                result.action(),
                result.membershipStatus(),
                result.pendingReason(),
                result.acceptedMembers(),
                result.pendingMembers(),
                result.capacityTotal(),
                result.full(),
                result.paymentSessionId(),
                result.changed(),
                result.reason(),
                counterDelta);
    }

    private EventParticipationActionResultDto withFull(
            EventParticipationActionResultDto result,
            boolean full) {
        if (result == null) {
            return null;
        }
        return new EventParticipationActionResultDto(
                result.sourceId(),
                result.slotSourceId(),
                result.action(),
                result.membershipStatus(),
                result.pendingReason(),
                result.acceptedMembers(),
                result.pendingMembers(),
                result.capacityTotal(),
                full,
                result.paymentSessionId(),
                result.changed(),
                result.reason(),
                result.counterDelta());
    }

    private UserActivityCounterDeltaDto eventActivityTransition(
            UserEventActivityState before,
            UserEventActivityState after,
            boolean eventChatAdded) {
        UserEventActivityState safeBefore = before == null ? UserEventActivityState.none() : before;
        UserEventActivityState safeAfter = after == null ? UserEventActivityState.none() : after;
        Integer chats = eventChatAdded ? 1 : null;
        Integer invitations = counterDirection(
                safeBefore.bucket() == UserEventActivityBucket.INVITATION,
                safeAfter.bucket() == UserEventActivityBucket.INVITATION);
        Integer events = counterDirection(
                safeBefore.bucket() == UserEventActivityBucket.ACTIVE,
                safeAfter.bucket() == UserEventActivityBucket.ACTIVE);
        Integer hosting = counterDirection(
                safeBefore.bucket() == UserEventActivityBucket.HOSTING,
                safeAfter.bucket() == UserEventActivityBucket.HOSTING);
        UserChatCounterDeltaDto chat = eventChatAdded
                ? new UserChatCounterDeltaDto(1, 1, null, null, null, null)
                : null;
        UserEventCounterDeltaDto event = new UserEventCounterDeltaDto(
                counterDirection(isAllEventBucket(safeBefore.bucket()), isAllEventBucket(safeAfter.bucket())),
                counterDirection(
                        safeBefore.bucket() == UserEventActivityBucket.ACTIVE,
                        safeAfter.bucket() == UserEventActivityBucket.ACTIVE),
                counterDirection(
                        safeBefore.bucket() == UserEventActivityBucket.PENDING,
                        safeAfter.bucket() == UserEventActivityBucket.PENDING),
                counterDirection(
                        safeBefore.bucket() == UserEventActivityBucket.INVITATION,
                        safeAfter.bucket() == UserEventActivityBucket.INVITATION),
                counterDirection(
                        safeBefore.bucket() == UserEventActivityBucket.HOSTING,
                        safeAfter.bucket() == UserEventActivityBucket.HOSTING),
                counterDirection(safeBefore.draft(), safeAfter.draft()),
                counterDirection(
                        safeBefore.bucket() == UserEventActivityBucket.TRASH,
                        safeAfter.bucket() == UserEventActivityBucket.TRASH));
        if (!hasValue(event.all(), event.active(), event.pending(), event.invitations(),
                event.hosting(), event.drafts(), event.trash())) {
            event = null;
        }
        if (!hasValue(chats, invitations, events, hosting, chat, event)) {
            return null;
        }
        return new UserActivityCounterDeltaDto(
                null,
                chats,
                invitations,
                events,
                hosting,
                null,
                null,
                null,
                null,
                null,
                null,
                chat,
                event,
                null,
                null,
                null,
                null,
                null);
    }

    private UserEventActivityState eventActivityState(
            ActivityEvent event,
            ActivitiesMembersService.OwnerMembersSnapshot snapshot,
            String userId) {
        String normalizedUserId = normalizeId(userId);
        if (event == null || !StringUtils.hasText(normalizedUserId)) {
            return UserEventActivityState.none();
        }
        boolean invited = containsUser(
                snapshot == null ? event.getInvitedMemberUserIds() : snapshot.invitedMemberUserIds(),
                normalizedUserId);
        boolean hosting = isEventHostForUser(event, snapshot, normalizedUserId);
        boolean pending = containsUser(
                    snapshot == null ? event.getPendingMemberUserIds() : snapshot.pendingMemberUserIds(),
                    normalizedUserId)
                || containsUser(
                    snapshot == null ? event.getPendingRequestMemberUserIds() : snapshot.pendingRequestMemberUserIds(),
                    normalizedUserId);
        boolean accepted = containsUser(
                snapshot == null ? event.getAcceptedMemberUserIds() : snapshot.acceptedMemberUserIds(),
                normalizedUserId);
        String status = safeText(event.getStatus());
        boolean trashed = Boolean.TRUE.equals(event.getIsTrashed())
                || ActivityEvent.STATUS_TRASHED.equals(status);
        if (trashed && (invited || hosting || pending || accepted)) {
            return UserEventActivityState.trash();
        }
        if (invited) {
            return new UserEventActivityState(UserEventActivityBucket.INVITATION, false);
        }
        if (hosting) {
            boolean draft = Boolean.FALSE.equals(event.getPublished())
                    || ActivityEvent.STATUS_DRAFT.equals(status);
            return new UserEventActivityState(UserEventActivityBucket.HOSTING, draft);
        }
        if (pending) {
            return new UserEventActivityState(UserEventActivityBucket.PENDING, false);
        }
        if (accepted) {
            return new UserEventActivityState(UserEventActivityBucket.ACTIVE, false);
        }
        return UserEventActivityState.none();
    }

    private boolean isEventHostForUser(
            ActivityEvent event,
            ActivitiesMembersService.OwnerMembersSnapshot snapshot,
            String userId) {
        String normalizedUserId = normalizeId(userId);
        if (event == null || !StringUtils.hasText(normalizedUserId)) {
            return false;
        }
        if (normalizedUserId.equals(normalizeId(event.getCreatorUserId()))) {
            return true;
        }
        if (snapshot != null) {
            return snapshot.hasAcceptedAdminRole(normalizedUserId);
        }
        return normalizeIds(event.getAdmins()).contains(normalizedUserId);
    }

    private boolean containsUser(Collection<String> userIds, String userId) {
        String normalizedUserId = normalizeId(userId);
        return StringUtils.hasText(normalizedUserId)
                && normalizeIds(userIds).contains(normalizedUserId);
    }

    private boolean isAllEventBucket(UserEventActivityBucket bucket) {
        return bucket == UserEventActivityBucket.ACTIVE
                || bucket == UserEventActivityBucket.PENDING
                || bucket == UserEventActivityBucket.INVITATION
                || bucket == UserEventActivityBucket.HOSTING;
    }

    private Integer counterDirection(boolean before, boolean after) {
        if (before == after) {
            return null;
        }
        return after ? 1 : -1;
    }

    private boolean hasValue(Object... values) {
        return values != null && java.util.Arrays.stream(values).anyMatch(Objects::nonNull);
    }

    private enum UserEventActivityBucket {
        NONE,
        ACTIVE,
        PENDING,
        INVITATION,
        HOSTING,
        TRASH
    }

    private record UserEventActivityState(UserEventActivityBucket bucket, boolean draft) {
        private static UserEventActivityState none() {
            return new UserEventActivityState(UserEventActivityBucket.NONE, false);
        }

        private static UserEventActivityState trash() {
            return new UserEventActivityState(UserEventActivityBucket.TRASH, false);
        }
    }

    private String pendingReasonForAction(boolean waitingList, boolean approvalRequested) {
        if (waitingList) {
            return "waitlist";
        }
        if (approvalRequested) {
            return "approval";
        }
        return null;
    }

    private String pendingReasonForDto(String pendingReason) {
        String normalized = safeText(pendingReason);
        if ("waitlist".equals(normalized)) {
            return "waitlist";
        }
        if ("approval".equals(normalized)) {
            return "approval";
        }
        return null;
    }

    private String pendingReasonForCheckoutState(String checkoutState, String pendingReason) {
        String normalizedState = safeText(checkoutState);
        if ("waiting".equals(normalizedState)) {
            return "waitlist";
        }
        if ("approval-pending".equals(normalizedState)) {
            return "approval";
        }
        if (StringUtils.hasText(normalizedState)) {
            return null;
        }
        return pendingReasonForDto(pendingReason);
    }

    private boolean isAcceptedMember(ActivitiesMembersService.OwnerMembersSnapshot snapshot, String userId) {
        String normalizedUserId = normalizeId(userId);
        return StringUtils.hasText(normalizedUserId)
                && snapshot != null
                && snapshot.acceptedMemberUserIds().contains(normalizedUserId);
    }

    private StageActionTarget resolveStageActionTarget(EventStageActionRequestDto request) {
        String action = safeText(request == null ? null : request.action());
        return switch (action) {
            case STAGE_ACTION_START -> new StageActionTarget(action, STAGE_STATUS_ACTIVE,
                    firstNonBlank(request == null ? null : request.reason(), "tournament-started"));
            case STAGE_ACTION_CLOSE -> new StageActionTarget(action, STAGE_STATUS_SCORE_REVIEW,
                    firstNonBlank(request == null ? null : request.reason(), "stage-closed"));
            case STAGE_ACTION_FINALIZE -> new StageActionTarget(action, STAGE_STATUS_FINALIZED,
                    firstNonBlank(request == null ? null : request.reason(), "stage-finalized"));
            case STAGE_ACTION_REOPEN -> new StageActionTarget(action, STAGE_STATUS_SCORE_REVIEW,
                    firstNonBlank(request == null ? null : request.reason(), "scores-reopened"));
            case STAGE_ACTION_SUSPEND -> new StageActionTarget(action, STAGE_STATUS_SUSPENDED,
                    firstNonBlank(request == null ? null : request.reason(), "manual-suspension"));
            case STAGE_ACTION_RESUME -> new StageActionTarget(action, STAGE_STATUS_SCORE_REVIEW,
                    firstNonBlank(request == null ? null : request.reason(), "manual-resume"));
            default -> null;
        };
    }

    private boolean canApplyStageAction(
            String action,
            SubEventItem stage,
            List<SubEventItem> stages,
            int stageIndex) {
        String status = normalizeStageStatus(stage == null ? null : stage.stageStatus());
        return switch (safeText(action)) {
            case STAGE_ACTION_START -> STAGE_STATUS_ERROR.equals(status)
                    || (STAGE_STATUS_START_REVIEW.equals(status) && isStageDatePassed(stage == null ? null : stage.startAt()));
            case STAGE_ACTION_CLOSE -> STAGE_STATUS_ERROR.equals(status)
                    || ((STAGE_STATUS_ACTIVE.equals(status) || STAGE_STATUS_START_REVIEW.equals(status))
                            && isStageDatePassed(stage == null ? null : stage.endAt()));
            case STAGE_ACTION_FINALIZE -> STAGE_STATUS_SCORE_REVIEW.equals(status);
            case STAGE_ACTION_REOPEN -> STAGE_STATUS_FINALIZED.equals(status) && canReopenScores(stages, stageIndex);
            case STAGE_ACTION_SUSPEND -> STAGE_STATUS_ACTIVE.equals(status) && isStageInScheduleWindow(stage);
            case STAGE_ACTION_RESUME -> STAGE_STATUS_SUSPENDED.equals(status);
            default -> false;
        };
    }

    private StageActionTarget effectiveStageActionTarget(StageActionTarget actionTarget, SubEventItem stage) {
        if (actionTarget == null || !STAGE_ACTION_RESUME.equals(actionTarget.action())) {
            return actionTarget;
        }
        String nextStatus = isStageDatePassed(stage == null ? null : stage.endAt())
                ? STAGE_STATUS_SCORE_REVIEW
                : STAGE_STATUS_ACTIVE;
        return new StageActionTarget(actionTarget.action(), nextStatus, actionTarget.reason());
    }

    private boolean isStageStartAllowed(List<SubEventItem> stages, int stageIndex) {
        if (stages == null || stageIndex < 0 || stageIndex >= stages.size()) {
            return false;
        }
        if (stageIndex == 0) {
            return true;
        }
        SubEventItem previousStage = stages.get(stageIndex - 1);
        return STAGE_STATUS_FINALIZED.equals(normalizeStageStatus(previousStage == null ? null : previousStage.stageStatus()));
    }

    private boolean canReopenScores(List<SubEventItem> stages, int stageIndex) {
        if (stages == null || stageIndex < 0 || stageIndex >= stages.size()) {
            return false;
        }
        for (int index = stageIndex + 1; index < stages.size(); index += 1) {
            SubEventItem laterStage = stages.get(index);
            if (!isTournamentStage(laterStage)) {
                continue;
            }
            String laterStatus = normalizeStageStatus(laterStage.stageStatus());
            boolean pristineActive = STAGE_STATUS_ACTIVE.equals(laterStatus)
                    && !StringUtils.hasText(safeText(laterStage.stageStatusUpdatedAt()))
                    && !StringUtils.hasText(safeText(laterStage.stageFinalizedAt()));
            if (!STAGE_STATUS_START_REVIEW.equals(laterStatus) && !pristineActive) {
                return false;
            }
        }
        return true;
    }

    private boolean isStageInScheduleWindow(SubEventItem stage) {
        long startMs = toSortableDate(stage == null ? null : stage.startAt());
        long endMs = toSortableDate(stage == null ? null : stage.endAt());
        long nowMs = System.currentTimeMillis();
        return startMs > 0L && endMs > 0L && startMs <= nowMs && nowMs <= endMs;
    }

    private boolean isStageDatePassed(String value) {
        long timestamp = toSortableDate(value);
        return timestamp > 0L && timestamp <= System.currentTimeMillis();
    }

    private EventStageActionResultDto toStageActionResult(
            String sourceId,
            SubEventItem stage,
            int stageIndex,
            String action,
            Boolean autoInviter) {
        if (stage == null) {
            return null;
        }
        return new EventStageActionResultDto(
                normalizeId(sourceId),
                normalizeId(stage.id()),
                Math.max(0, stageIndex),
                safeText(action),
                firstNonBlank(stage.stageStatus(), STAGE_STATUS_START_REVIEW),
                safeText(stage.stageStatusReason()),
                safeText(stage.stageStatusUpdatedAt()),
                safeText(stage.stageFinalizedAt()),
                safeText(stage.stageFinalizedByUserId()),
                stage.stageResultRevision(),
                autoInviter);
    }

    private int resolveStageIndex(List<SubEventItem> stages, String subEventId, Integer fallbackIndex) {
        if (stages == null || stages.isEmpty()) {
            return -1;
        }
        String normalizedSubEventId = normalizeId(subEventId);
        if (StringUtils.hasText(normalizedSubEventId)) {
            for (int index = 0; index < stages.size(); index += 1) {
                SubEventItem candidate = stages.get(index);
                if (candidate != null && normalizedSubEventId.equals(normalizeId(candidate.id()))) {
                    return index;
                }
            }
        }
        int index = fallbackIndex == null ? -1 : fallbackIndex;
        return index >= 0 && index < stages.size() ? index : -1;
    }

    private String normalizeStageStatus(String status) {
        String normalized = safeText(status).toUpperCase(Locale.ROOT);
        return switch (normalized) {
            case STAGE_STATUS_START_REVIEW -> STAGE_STATUS_START_REVIEW;
            case STAGE_STATUS_SCORE_REVIEW -> STAGE_STATUS_SCORE_REVIEW;
            case STAGE_STATUS_FINALIZED -> STAGE_STATUS_FINALIZED;
            case STAGE_STATUS_SUSPENDED -> STAGE_STATUS_SUSPENDED;
            case STAGE_STATUS_ERROR -> STAGE_STATUS_ERROR;
            default -> STAGE_STATUS_ACTIVE;
        };
    }

    private String normalizeEventStatus(String status) {
        String normalized = safeText(status).toUpperCase(Locale.ROOT);
        return switch (normalized) {
            case ActivityEvent.STATUS_DRAFT -> ActivityEvent.STATUS_DRAFT;
            case ActivityEvent.STATUS_TRASHED -> ActivityEvent.STATUS_TRASHED;
            case ActivityEvent.STATUS_UNDER_REVIEW -> ActivityEvent.STATUS_UNDER_REVIEW;
            case ActivityEvent.STATUS_BLOCKED -> ActivityEvent.STATUS_BLOCKED;
            case ActivityEvent.STATUS_DELETED -> ActivityEvent.STATUS_DELETED;
            case ActivityEvent.STATUS_INACTIVE -> ActivityEvent.STATUS_INACTIVE;
            default -> ActivityEvent.STATUS_ACTIVE;
        };
    }

    private SubEventItem copySubEventWithStageStatus(
            SubEventItem subEvent,
            String stageStatus,
            String stageStatusReason,
            String stageStatusUpdatedAt,
            String stageFinalizedAt,
            String stageFinalizedByUserId) {
        int resultRevision = safeCount(subEvent.stageResultRevision());
        if (resultRevision == 0
                && STAGE_STATUS_FINALIZED.equals(normalizeStageStatus(subEvent.stageStatus()))) {
            resultRevision = 1;
        }
        if (STAGE_STATUS_FINALIZED.equals(normalizeStageStatus(stageStatus))
                && !STAGE_STATUS_FINALIZED.equals(normalizeStageStatus(subEvent.stageStatus()))) {
            resultRevision += 1;
        }
        return copySubEventWithStageStatus(
                subEvent,
                stageStatus,
                stageStatusReason,
                stageStatusUpdatedAt,
                stageFinalizedAt,
                stageFinalizedByUserId,
                resultRevision);
    }

    private SubEventItem copySubEventWithStageStatus(
            SubEventItem subEvent,
            String stageStatus,
            String stageStatusReason,
            String stageStatusUpdatedAt,
            String stageFinalizedAt,
            String stageFinalizedByUserId,
            Integer stageResultRevision) {
        return new SubEventItem(
                subEvent.id(),
                subEvent.name(),
                subEvent.description(),
                subEvent.startAt(),
                subEvent.endAt(),
                subEvent.location(),
                subEvent.createdByUserId(),
                subEvent.tournamentGroupCapacityMin(),
                subEvent.tournamentGroupCapacityMax(),
                subEvent.tournamentLeaderboardType(),
                subEvent.tournamentAdvancePerGroup(),
                subEvent.optional(),
                subEvent.pricing(),
                subEvent.capacityMin(),
                subEvent.capacityMax(),
                subEvent.membersAccepted(),
                subEvent.membersPending(),
                subEvent.groupsPending(),
                subEvent.carsPending(),
                subEvent.accommodationPending(),
                subEvent.suppliesPending(),
                subEvent.carsAccepted(),
                subEvent.accommodationAccepted(),
                subEvent.suppliesAccepted(),
                subEvent.carsCapacityMin(),
                subEvent.carsCapacityMax(),
                subEvent.accommodationCapacityMin(),
                subEvent.accommodationCapacityMax(),
                subEvent.suppliesCapacityMin(),
                subEvent.suppliesCapacityMax(),
                subEvent.slotStartOffsetMinutes(),
                subEvent.slotDurationMinutes(),
                stageStatus,
                stageStatusReason,
                stageStatusUpdatedAt,
                stageFinalizedAt,
                stageFinalizedByUserId,
                stageResultRevision,
                subEvent.groups());
    }

    private void runInitialAutoInviteBatch(List<ActivityEvent> updated) {
        if (updated == null || updated.isEmpty() || eventSchedulerProvider == null) {
            return;
        }
        LinkedHashSet<String> sourceIds = new LinkedHashSet<>();
        for (ActivityEvent event : updated) {
            if (event == null || !Boolean.TRUE.equals(event.getAutoInviter()) || !Boolean.TRUE.equals(event.getPublished())) {
                continue;
            }
            String sourceId = normalizeId(event.getSourceId());
            if (StringUtils.hasText(sourceId)) {
                sourceIds.add(sourceId);
            }
        }
        if (sourceIds.isEmpty()) {
            return;
        }
        EventScheduler scheduler = eventSchedulerProvider.getIfAvailable();
        if (scheduler != null) {
            scheduler.generatePriorityPlansForEvents(sourceIds);
        }
    }

    private void enqueueStageStatusNotifications(
            ActivityEvent event, String ownerId,
            SubEventItem stage,
            String action,
            String nextStatus,
            String actorUserId,
            boolean finalStage,
            TournamentResultSummary resultSummary) {
        if (notificationOutboxService == null || event == null || stage == null) {
            return;
        }
        String eventId = normalizeId(event.getSourceId());
        if (!StringUtils.hasText(eventId)) {
            return;
        }
        String stageTitle = stageTitle(stage);
        Map<String, String> stageNotificationPayload = tournamentStageNotificationPayload(event, stage);
        if (STAGE_ACTION_START.equals(action)) {
            enqueueTournamentStartedNotification(event, stage, ownerId, actorUserId);
            return;
        }
        if (STAGE_ACTION_REOPEN.equals(action)) {
            Map<String, String> reviewPayload = new LinkedHashMap<>(stageNotificationPayload);
            reviewPayload.put("notification_title_key", "notification.event.stage.scores-under-review.title");
            reviewPayload.put("notification_message_key", "notification.event.stage.scores-under-review.message");
            reviewPayload.put("notification_tone", "info");
            enqueueEventNotification(
                    "event-stage-scores-under-review",
                    event,
                    "event-stage-participants",
                    excludingActor(stageAudience(event, ownerId, stage), actorUserId),
                    stageTitle + " scores under review",
                    stageTitle + " scores were reopened and are under review.",
                    action,
                    stageTitle,
                    actorUserId,
                    reviewPayload);
            return;
        }
        if (STAGE_STATUS_SCORE_REVIEW.equals(nextStatus)) {
            List<String> adminUserIds = resolveAdminUserIds(eventId, event.getCreatorUserId());
            List<String> audienceUserIds = stageEventAudience(event, ownerId);
            enqueueEventNotification(
                    "event-stage-review",
                    event,
                    "event-admins",
                    adminUserIds,
                    "Tournament scores need review",
                    stageTitle + " is closed. Please fill scores and finalize the stage.",
                    action,
                    stageTitle,
                    actorUserId);
            enqueueEventNotification(
                    "event-stage-closed",
                    event,
                    "event-participants",
                    audienceUserIds,
                    "Tournament stage closed",
                    stageTitle + " is closed while scores are reviewed.",
                    action,
                    stageTitle,
                    actorUserId);
            return;
        }
        if (STAGE_STATUS_FINALIZED.equals(nextStatus)) {
            List<String> participants = resultSummary.participants() == null
                    ? stageAudience(event, ownerId, stage) : resultSummary.participants();
            Map<String, String> finalizedPayload = new LinkedHashMap<>(stageNotificationPayload);
            finalizedPayload.put("notification_title_key", "notification.event.stage.finalized.title");
            finalizedPayload.put("notification_message_key", "notification.event.stage.finalized.message");
            finalizedPayload.put("notification_tone", "info");
            enqueueEventNotification(
                    "event-stage-finalized",
                    event,
                    "event-stage-participants",
                    excludingActor(participants, actorUserId),
                    stageTitle + " finalized",
                    stageTitle + " has been finalized.",
                    action,
                    stageTitle,
                    actorUserId,
                    finalizedPayload);
            if (finalStage) {
                enqueueTournamentFinalOutcomeNotifications(event, stage, action, resultSummary, participants);
            }
            return;
        }
        if (STAGE_STATUS_SUSPENDED.equals(nextStatus)) {
            List<String> audienceUserIds = stageEventAudience(event, ownerId);
            enqueueEventNotification(
                    "event-tournament-suspended",
                    event,
                    "event-participants",
                    audienceUserIds,
                    "Tournament suspended",
                    stageTitle + " is paused while the organizers review it.",
                    action,
                    stageTitle,
                    actorUserId);
        }
    }

    private void enqueueTournamentStartedNotification(
            ActivityEvent event,
            SubEventItem stage, String ownerId,
            String actorUserId) {
        if (notificationOutboxService == null || event == null || stage == null) {
            return;
        }
        String stageTitle = stageTitle(stage);
        Map<String, String> payload = new LinkedHashMap<>(tournamentStageNotificationPayload(event, stage));
        payload.put("notification_avatar_tone", "stage");
        payload.put("notification_avatar_icon", "emoji_events");
        payload.put("notification_title_key", "notification.event.stage.started.title");
        payload.put("notification_message_key", "notification.event.stage.started.message");
        enqueueEventNotification(
                "event-tournament-started",
                event,
                "event-participants",
                excludingActor(stageAudience(event, ownerId, stage), actorUserId),
                stageTitle + " started",
                stageTitle + " has started. Groups are ready.",
                STAGE_ACTION_START,
                stageTitle,
                actorUserId,
                payload);
    }

    private Map<String, String> tournamentStageNotificationPayload(
            ActivityEvent event,
            SubEventItem stage) {
        List<SubEventItem> tournamentStages = runtimeStageSequence(event).stream()
                .filter(this::isTournamentStage)
                .toList();
        int stageIndex = 0;
        for (int index = 0; index < tournamentStages.size(); index += 1) {
            if (sameStage(tournamentStages.get(index), stage)) {
                stageIndex = index + 1;
                break;
            }
        }
        Map<String, String> payload = new LinkedHashMap<>();
        payload.put("stageIndex", Integer.toString(Math.max(1, stageIndex)));
        payload.put("stageTotal", Integer.toString(Math.max(1, tournamentStages.size())));
        int resultRevision = Math.max(0, safeCount(stage.stageResultRevision()));
        if (resultRevision > 1) {
            payload.put("stageResultRevision", Integer.toString(resultRevision));
        }
        return payload;
    }

    private List<String> excludingActor(List<String> users, String actor) {
        String id = normalizeId(actor);
        return users.stream().filter(user -> !user.equals(id)).toList();
    }

    private List<String> stageEventAudience(ActivityEvent event, String owner) {
        if (owner.equals(normalizeId(event.getSourceId()))) return eventAudienceUserIds(event);
        var snapshot = activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, owner);
        return snapshot == null ? List.of() : List.copyOf(snapshot.acceptedMemberUserIds());
    }

    private List<String> stageAudience(ActivityEvent event, String owner, SubEventItem stage) {
        return activitiesEventLeaderboardService.stageAudience(owner, event, stage)
                .orElseGet(() -> stageEventAudience(event, owner));
    }

    private void enqueueTournamentFinalOutcomeNotifications(
            ActivityEvent event,
            SubEventItem stage,
            String action,
            TournamentResultSummary resultSummary,
            List<String> participants) {
        LinkedHashSet<String> finalistUserIds = new LinkedHashSet<>(participants);
        LinkedHashSet<String> winnerUserIds = new LinkedHashSet<>(
                resultSummary == null ? List.of() : resultSummary.normalizedWinnerUserIds());
        winnerUserIds.retainAll(finalistUserIds);
        if (winnerUserIds.isEmpty()) {
            return;
        }
        LinkedHashSet<String> nonWinnerUserIds = new LinkedHashSet<>(finalistUserIds);
        nonWinnerUserIds.removeAll(winnerUserIds);
        String stageTitle = stageTitle(stage);
        Map<String, String> commonPayload = new LinkedHashMap<>(tournamentStageNotificationPayload(event, stage));
        commonPayload.put("eventScope", "tournament-outcome");
        commonPayload.put("senderName", TOURNAMENT_SYSTEM_NAME);
        commonPayload.put("notification_avatar_tone", "stage");
        commonPayload.put("notification_avatar_icon", "emoji_events");
        commonPayload.put("tournamentComplete", "true");

        Map<String, String> winnerPayload = new LinkedHashMap<>(commonPayload);
        winnerPayload.put("notification_title_key", "notification.event.tournament.won.title");
        winnerPayload.put("notification_message_key", "notification.event.tournament.won.message");
        winnerPayload.put("notification_tone", "success");
        enqueueEventNotification(
                "event-tournament-won",
                event,
                "event-tournament-winners",
                List.copyOf(winnerUserIds),
                "Won the tournament",
                "You won in " + stageTitle + ".",
                action,
                stageTitle,
                TOURNAMENT_SYSTEM_USER_ID,
                winnerPayload);

        Map<String, String> nonWinnerPayload = new LinkedHashMap<>(commonPayload);
        nonWinnerPayload.put("notification_title_key", "notification.event.tournament.not-won.title");
        nonWinnerPayload.put("notification_message_key", "notification.event.tournament.not-won.message");
        nonWinnerPayload.put("notification_tone", "warning");
        enqueueEventNotification(
                "event-tournament-not-won",
                event,
                "event-tournament-non-winners",
                List.copyOf(nonWinnerUserIds),
                "Did not win the tournament",
                "You did not win in " + stageTitle + ".",
                action,
                stageTitle,
                TOURNAMENT_SYSTEM_USER_ID,
                nonWinnerPayload);
    }

    private TournamentResultSummary resolveTournamentResultSummary(
            String owner, SubEventItem stage, boolean finalized) {
        if (!finalized || stage == null || activitiesEventLeaderboardService == null) {
            return TournamentResultSummary.empty();
        }
        String eventId = normalizeId(owner);
        String stageId = normalizeId(stage.id());
        if (!StringUtils.hasText(eventId) || !StringUtils.hasText(stageId)) {
            return TournamentResultSummary.empty();
        }
        try {
            EventLeaderboardStateDto state = activitiesEventLeaderboardService.queryTournamentState(eventId, stageId);
            if (state == null || state.groups().isEmpty()) return TournamentResultSummary.empty();
            LinkedHashSet<String> winnerUserIds = resolveAdvancingMemberIds(state);
            return new TournamentResultSummary(
                    List.copyOf(winnerUserIds),
                    resolveWinnerNames(state, winnerUserIds),
                    state.groups().stream().flatMap(group -> group.members().stream())
                            .map(EventLeaderboardMemberDto::memberId).distinct().toList());
        } catch (RuntimeException exception) {
            LOGGER.debug("Unable to resolve final tournament result summary for event {} stage {}.", eventId, stageId, exception);
            return TournamentResultSummary.empty();
        }
    }

    private List<String> resolveWinnerNames(
            EventLeaderboardStateDto state,
            Collection<String> winnerUserIds) {
        if (state == null || state.groups() == null || state.groups().isEmpty()) {
            return List.of();
        }
        LinkedHashMap<String, String> namesByMemberId = new LinkedHashMap<>();
        for (EventLeaderboardGroupDto group : state.groups()) {
            if (group == null) {
                continue;
            }
            collectMemberNames(namesByMemberId, group);
        }
        return normalizeIds(winnerUserIds).stream()
                .map(memberId -> firstNonBlank(namesByMemberId.get(memberId), memberId))
                .filter(StringUtils::hasText)
                .distinct()
                .toList();
    }

    private LinkedHashSet<String> resolveAdvancingMemberIds(EventLeaderboardStateDto state) {
        LinkedHashSet<String> advancingMemberIds = new LinkedHashSet<>();
        if (state == null || state.groups() == null) {
            return advancingMemberIds;
        }
        for (EventLeaderboardGroupDto group : state.groups()) {
            if (group == null) {
                continue;
            }
            if (group.advancingMemberIds() != null && !group.advancingMemberIds().isEmpty()) {
                group.advancingMemberIds().stream()
                        .map(ActivityEventMapper::normalizeId)
                        .filter(StringUtils::hasText)
                        .forEach(advancingMemberIds::add);
                continue;
            }
            int winnerCount = Math.max(1, group.advancePerGroup() == null ? 0 : group.advancePerGroup());
            if (group.fifaRows() != null && !group.fifaRows().isEmpty()) {
                group.fifaRows().stream()
                        .filter(Objects::nonNull)
                        .filter(row -> "A".equals(row.participantState()))
                        .limit(winnerCount)
                        .map(EventLeaderboardFifaStandingRowDto::memberId)
                        .map(ActivityEventMapper::normalizeId)
                        .filter(StringUtils::hasText)
                        .forEach(advancingMemberIds::add);
            } else if (group.scoreRows() != null && !group.scoreRows().isEmpty()) {
                group.scoreRows().stream()
                        .filter(Objects::nonNull)
                        .filter(row -> "A".equals(row.participantState()))
                        .limit(winnerCount)
                        .map(EventLeaderboardScoreStandingRowDto::memberId)
                        .map(ActivityEventMapper::normalizeId)
                        .filter(StringUtils::hasText)
                        .forEach(advancingMemberIds::add);
            }
        }
        return advancingMemberIds;
    }

    private void collectMemberNames(Map<String, String> namesByMemberId, EventLeaderboardGroupDto group) {
        if (group == null) {
            return;
        }
        if (group.members() != null) {
            for (EventLeaderboardMemberDto member : group.members()) {
                if (member == null) {
                    continue;
                }
                String memberId = normalizeId(member.memberId());
                if (StringUtils.hasText(memberId)) {
                    namesByMemberId.putIfAbsent(memberId, safeText(member.memberName()));
                }
            }
        }
        if (group.scoreRows() != null) {
            for (EventLeaderboardScoreStandingRowDto row : group.scoreRows()) {
                if (row == null) {
                    continue;
                }
                String memberId = normalizeId(row.memberId());
                if (StringUtils.hasText(memberId)) {
                    namesByMemberId.putIfAbsent(memberId, safeText(row.memberName()));
                }
            }
        }
        if (group.fifaRows() != null) {
            for (EventLeaderboardFifaStandingRowDto row : group.fifaRows()) {
                if (row == null) {
                    continue;
                }
                String memberId = normalizeId(row.memberId());
                if (StringUtils.hasText(memberId)) {
                    namesByMemberId.putIfAbsent(memberId, safeText(row.memberName()));
                }
            }
        }
    }

    private String tournamentFinalizedChatText(TournamentResultSummary summary) {
        String winnerSummary = summary == null ? "" : summary.shortWinnerSummary();
        if (!StringUtils.hasText(winnerSummary)) {
            return "The tournament has been finalized. Results are ready.";
        }
        return "The tournament has been finalized. " + winnerSummary + ".";
    }

    private void enqueueEventNotification(
            String type,
            ActivityEvent event,
            String recipientScope,
            List<String> recipientUserIds,
            String title,
            String body,
            String action,
            String stageTitle,
            String actorUserId) {
        enqueueEventNotification(
                type,
                event,
                recipientScope,
                recipientUserIds,
                title,
                body,
                action,
                stageTitle,
                actorUserId,
                Map.of());
    }

    private void enqueueEventNotification(
            String type,
            ActivityEvent event,
            String recipientScope,
            List<String> recipientUserIds,
            String title,
            String body,
            String action,
            String stageTitle,
            String actorUserId,
            Map<String, String> additionalPayload) {
        List<String> recipients = normalizeIds(recipientUserIds);
        if (recipients.isEmpty()) {
            return;
        }
        String eventId = normalizeId(event.getSourceId());
        Map<String, String> payload = new LinkedHashMap<>();
        payload.put("eventId", eventId);
        payload.put("eventTitle", safeText(event.getTitle()));
        payload.put("stageTitle", safeText(stageTitle));
        payload.put("stageAction", safeText(action));
        if (additionalPayload != null) {
            additionalPayload.forEach((key, value) -> {
                if (StringUtils.hasText(safeText(key)) && StringUtils.hasText(safeText(value))) {
                    payload.put(key, value);
                }
            });
        }
        String resultRevision = safeText(payload.get("stageResultRevision"));
        notificationOutboxService.enqueue(new NotificationIntent(
                type,
                "event",
                eventId,
                recipientScope,
                recipients,
                title,
                body,
                "/game",
                firstNonBlank(event.getImageUrl(), "/assets/logo/heart.webp"),
                "/assets/logo/heart.webp",
                type + "-" + eventId
                        + (StringUtils.hasText(resultRevision) ? "-r" + resultRevision : ""),
                payload,
                actorUserId));
    }

    private void notifyParticipantsWhenTicketingEnabled(
            ActivityEvent previous,
            ActivityEvent event,
            ActivitiesMembersService.OwnerMembersSnapshot members,
            String actorUserId) {
        if (notificationOutboxService == null
                || previous == null
                || event == null
                || Boolean.TRUE.equals(previous.getTicketing())
                || !Boolean.TRUE.equals(event.getTicketing())) {
            return;
        }
        LinkedHashSet<String> recipientUserIds = new LinkedHashSet<>(members == null
                ? resolveAcceptedMemberUserIds(event)
                : members.acceptedMemberUserIds());
        recipientUserIds.remove(normalizeId(event.getCreatorUserId()));
        recipientUserIds.removeIf(userId -> !StringUtils.hasText(normalizeId(userId)));
        if (recipientUserIds.isEmpty()) {
            return;
        }
        String eventId = normalizeId(event.getSourceId());
        String eventTitle = firstNonBlank(event.getTitle(), "Event");
        Map<String, String> payload = new LinkedHashMap<>();
        payload.put("eventId", eventId);
        payload.put("eventTitle", eventTitle);
        payload.put("eventScope", "tickets");
        payload.put("ticketing", "enabled");
        notificationOutboxService.enqueue(new NotificationIntent(
                "event-ticketing-enabled",
                "event",
                eventId,
                "accepted-participants",
                recipientUserIds,
                "Your event ticket is ready",
                "Ticketing is now enabled for " + eventTitle + ". Open Tickets to view your entry code.",
                "/game",
                firstNonBlank(event.getImageUrl(), "/assets/logo/heart.webp"),
                "/assets/logo/heart.webp",
                "event-ticketing-enabled-" + eventId,
                payload,
                actorUserId));
    }

    private List<String> eventAudienceUserIds(ActivityEvent event) {
        if (event == null) {
            return List.of();
        }
        LinkedHashSet<String> userIds = new LinkedHashSet<>();
        String eventId = normalizeId(event.getSourceId());
        if (StringUtils.hasText(eventId)) {
            userIds.addAll(resolveAdminUserIds(eventId, event.getCreatorUserId()));
        }
        userIds.addAll(resolveAcceptedMemberUserIds(event));
        return new ArrayList<>(userIds);
    }

    private void enqueueTournamentStartReviewNotifications(List<ActivityEvent> events, String actorUserId) {
        if (notificationOutboxService == null || events == null || events.isEmpty()) {
            return;
        }
        for (ActivityEvent event : computePreferredEventRecords(events)) {
            if (event == null || !Boolean.TRUE.equals(event.getPublished())) {
                continue;
            }
            String eventId = normalizeId(event.getSourceId());
            if (!StringUtils.hasText(eventId)) {
                continue;
            }
            SubEventItem firstStage = firstTournamentStage(event.getSubEvents());
            if (firstStage == null || !STAGE_STATUS_START_REVIEW.equals(normalizeStageStatus(firstStage.stageStatus()))) {
                continue;
            }
            String stageTitle = stageTitle(firstStage);
            enqueueEventNotification(
                    "event-tournament-start-review",
                    event,
                    "event-admins",
                    resolveAdminUserIds(eventId, event.getCreatorUserId()),
                    "Tournament needs start review",
                    "Finalize members and start " + stageTitle + " when ready.",
                    "start-review",
                    stageTitle,
                    actorUserId);
        }
    }

    private void postStageChatMessage(
            ActivityEvent event,
            SubEventItem stage,
            String action,
            String nextStatus,
            boolean finalStage,
            TournamentResultSummary resultSummary) {
        if (chatService == null || event == null || stage == null) {
            return;
        }
        String eventId = normalizeId(event.getSourceId());
        if (!StringUtils.hasText(eventId)) {
            return;
        }
        String stageTitle = stageTitle(stage);
        String text;
        if (STAGE_ACTION_START.equals(action)) {
            text = "The tournament has started at " + stageTitle + ".";
        } else if (STAGE_ACTION_REOPEN.equals(action)) {
            text = "Scores for " + stageTitle + " were reopened.";
        } else if (STAGE_ACTION_RESUME.equals(action)) {
            text = "Tournament review resumed at " + stageTitle + ".";
        } else if (STAGE_STATUS_SCORE_REVIEW.equals(nextStatus)) {
            text = stageTitle + " was closed for score review.";
        } else if (STAGE_STATUS_FINALIZED.equals(nextStatus)) {
            text = finalStage ? tournamentFinalizedChatText(resultSummary) : stageTitle + " was finalized.";
        } else if (STAGE_STATUS_SUSPENDED.equals(nextStatus)) {
            text = "The tournament was suspended at " + stageTitle + ".";
        } else {
            text = stageTitle + " was updated.";
        }
        chatService.postSystemMessage(eventId, text, action);
    }

    private void maybePostMemberLeftMessage(EventActionRequestDto request) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        String sourceId = request == null ? null : normalizeId(request.sourceId());
        if (viewer == null || chatService == null || !StringUtils.hasText(sourceId)) {
            return;
        }
        ActivityEvent preferred = findPreferredEventRecord(sourceId);
        if (preferred == null || isViewerAdmin(preferred, viewer.userId())) {
            return;
        }
        chatService.postSystemMessage(
                sourceId,
                firstNonBlank(viewer.user().getName(), viewer.userId(), "A member") + " left the event.",
                "member-left");
    }

    private String stageTitle(SubEventItem stage) {
        return firstNonBlank(stage == null ? null : stage.name(), stage == null ? null : stage.id(), "Stage");
    }

    private boolean isConfirmedBooking(EventActionRequestDto request, ActivityEvent preferred) {
        return Boolean.TRUE.equals(request == null ? null : request.bookingConfirmed());
    }

    private boolean isWaitlistRequested(EventActionRequestDto request) {
        return "waitlist".equals(pendingReasonForCheckoutState(
                request == null ? null : request.checkoutState(),
                request == null ? null : request.pendingReason()));
    }

    private boolean isApprovalRequested(EventActionRequestDto request) {
        return "approval".equals(pendingReasonForCheckoutState(
                request == null ? null : request.checkoutState(),
                request == null ? null : request.pendingReason()));
    }

    private boolean isRecordFull(ActivityEvent record) {
        if (record == null) {
            return false;
        }
        if (isSlotParentRecord(record)) {
            return slotParentFull(record.getUpcomingSlots());
        }
        if (Boolean.TRUE.equals(record.getFull())) {
            return true;
        }
        return directRecordFull(record);
    }

    private boolean resolveFullForActionResult(ActivityEvent record, int acceptedMembers, int capacityTotal) {
        if (record != null && isSlotParentRecord(record)) {
            return slotParentFull(record.getUpcomingSlots());
        }
        if (record != null && Boolean.TRUE.equals(record.getFull())) {
            return true;
        }
        return capacityTotal > 0 && acceptedMembers >= capacityTotal;
    }

    private boolean slotParentFull(List<EventSlotOccurrenceDto> slots) {
        return EventSlotReadModelService.slotParentFull(slots);
    }

    private boolean slotOccurrenceFull(EventSlotOccurrenceDto slot) {
        return EventSlotReadModelService.slotOccurrenceFull(slot);
    }

    private boolean directRecordFull(ActivityEvent record) {
        if (record == null) {
            return false;
        }
        int capacityTotal = normalizeCount(record.getCapacityTotal());
        if (capacityTotal <= 0) {
            return false;
        }
        return Math.max(normalizeCount(record.getAcceptedMembers()), resolveAcceptedMemberUserIds(record).size()) >= capacityTotal;
    }

    private void recordJoinPayment(
            EventActionRequestDto request,
            String userId,
            String sourceId,
            String slotSourceId,
            String bookingStartAtIso,
            String bookingEndAtIso,
            ActivityEvent preferred) {
        String paymentSessionId = request == null ? null : normalizeId(request.paymentSessionId());
        if (!StringUtils.hasText(paymentSessionId)) {
            return;
        }
        paymentService.recordEventJoin(
                paymentSessionId,
                userId,
                sourceId,
                slotSourceId,
                bookingStartAtIso,
                bookingEndAtIso,
                preferred == null || preferred.getPricing() == null ? null : preferred.getPricing().cancellationPolicy());
    }

    private void maybeApplyLeaveCancellationRefund(EventActionRequestDto request) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        String sourceId = request == null ? null : normalizeId(request.sourceId());
        if (viewer == null || !StringUtils.hasText(sourceId)) {
            return;
        }

        ActivityEvent preferred = findPreferredEventRecord(sourceId);
        if (preferred == null) {
            return;
        }
        if (viewer.userId().equals(normalizeId(preferred.getCreatorUserId()))) {
            return;
        }

        String fallbackStartAtIso = resolveRequestedBookingStartAtIso(preferred, request.slotSourceId());
        paymentService.cancelEventBooking(
                viewer.userId(),
                sourceId,
                fallbackStartAtIso,
                preferred.getPricing() == null ? null : preferred.getPricing().cancellationPolicy());
    }

    private String resolveRequestedBookingStartAtIso(ActivityEvent preferred, String slotSourceId) {
        String normalizedSlotSourceId = normalizeId(slotSourceId);
        if (StringUtils.hasText(normalizedSlotSourceId)) {
            ActivityEvent slotRecord = loadEventDocumentsBySourceIds(List.of(normalizedSlotSourceId)).stream()
                    .filter(this::isGeneratedSlotRecord)
                    .findFirst()
                    .orElse(null);
            if (slotRecord != null && StringUtils.hasText(slotRecord.getStartAtIso())) {
                return slotRecord.getStartAtIso();
            }
        }
        return preferred == null ? null : preferred.getStartAtIso();
    }

    public EventDto sync(EventDetailDto request) {
        if (request == null) {
            return null;
        }
        String sourceId = normalizeId(request.id());
        if (!StringUtils.hasText(sourceId)) {
            return null;
        }

        ViewerContext actor = resolveViewer(request.creatorUserId());
        String actorUserId = actor == null ? normalizeId(request.creatorUserId()) : actor.userId();
        if (!StringUtils.hasText(actorUserId)) {
            return null;
        }

        DiscoveryProfile creator = actor != null ? actor.user() : usersRepository.findByUserId(actorUserId).orElse(null);
        String ownerUserId = normalizeId(request.creatorUserId());
        if (!StringUtils.hasText(ownerUserId)) {
            ownerUserId = actorUserId;
        }
        ActivityEvent existing = activityEventsRepository
                .findByOwnerUserIdAndSourceId(ownerUserId, sourceId)
                .orElse(null);
        boolean publishedManageUpdate = isPublishedEventManageUpdate(existing);
        boolean allowed = existing == null
                ? accessControlService.canCurrentActorCreateEvent(ownerUserId, sourceId)
                : accessControlService.canCurrentActorEditEvent(sourceId);
        if (!allowed || creator == null) return null;
        if (existing == null) {
            // Membership and runtime data are shared by all copies of the same event.
            if (activityEventsRepository.existsBySourceId(sourceId)) return null;
        } else if (!Objects.equals(normalizeId(existing.getWorkspaceGroupId()), normalizeId(creator.getWorkspaceGroupId()))) {
            return null;
        }
        ActivitiesMembersService.OwnerMembersSnapshot syncedMembersSnapshot =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, sourceId);
        ActivityEvent baseRecord = buildSyncedRecord(request, creator, actorUserId, sourceId, existing, syncedMembersSnapshot);
        if (isPublishedEventManageNoOp(existing, baseRecord)) {
            return toEventDto(existing, actor);
        }
        String paymentSessionId = normalizeId(request.paymentSessionId());
        String paymentSlotId = request.nextSlot() == null ? null : normalizeId(request.nextSlot().id());
        if (StringUtils.hasText(paymentSessionId)
                && !paymentService.matchesEventBooking(paymentSessionId, actorUserId, sourceId, paymentSlotId)) {
            throw new ResponseStatusException(HttpStatus.FORBIDDEN);
        }
        if (!publishedManageUpdate && EventCancellationService.paidTermsChanged(existing, baseRecord)) {
            baseRecord.setPaidTermsChangedAtIso(Instant.now().toString());
            baseRecord.setPaidTermsRefundsPending(true);
            baseRecord.setPaidTermsChangedBy(actorUserId);
        }
        EventDefinitionChangeSummary definitionChange = eventDefinitionChangeSummary(existing, baseRecord);
        Set<String> preChangeAssignedAudienceUserIds = definitionChange.changed()
                ? activeSubEventResourceAudienceUserIds(sourceId)
                : Set.of();
        List<ActivityEvent> savedDocuments;
        try {
            savedDocuments = activityEventsRepository.saveAll(List.of(baseRecord));
        } catch (org.springframework.dao.DuplicateKeyException conflict) {
            throw new ResponseStatusException(HttpStatus.CONFLICT, null, conflict);
        }
        if (contentModeration != null && !"DR".equals(baseRecord.getStatus()) && !Boolean.TRUE.equals(baseRecord.getGenerated())) {
            contentModeration.register("event", sourceId, baseRecord.getCreatorUserId(), baseRecord.getTitle(), baseRecord.getImageUrl());
        }
        ActivitiesMembersService.OwnerMembersSnapshot canonicalMembersSnapshot =
                activitiesMembersService.ensureEventCreatorAdminMembership(sourceId, actorUserId);
        List<ActivityEvent> canonicalDocuments = activityEventsRepository.findBySourceId(sourceId).stream()
                .filter(Objects::nonNull)
                .toList();
        if (!canonicalDocuments.isEmpty()) {
            savedDocuments = canonicalDocuments;
        }
        syncMainEventRuntimeItem(baseRecord, actorUserId);
        affinityRecomputeTaskService.enqueueEventChanged(sourceId, actorUserId);
        Set<String> removedRuntimeAudienceUserIds = definitionChange.removedSubEventIds().isEmpty()
                ? Set.of()
                : markDeletedRuntimeStateForRemovedDefinitions(sourceId, definitionChange.removedSubEventIds(), actorUserId);
        scheduleEventDefinitionChangedNotification(
                sourceId,
                baseRecord,
                definitionChange,
                preChangeAssignedAudienceUserIds,
                removedRuntimeAudienceUserIds,
                actorUserId,
                false);
        schedulePublicWatchlistEventChangedNotification(
                sourceId,
                savedDocuments,
                publicWatchlistChangeReasons(existing, baseRecord, definitionChange),
                actorUserId);
        Map<String, String> telemetryTags = new LinkedHashMap<>();
        String city = safeText(request.creatorCity());
        if (!StringUtils.hasText(city)) {
            city = safeText(request.location());
        }
        if (StringUtils.hasText(city)) {
            telemetryTags.put("city", city);
        }
        if (request.topics() != null) {
            request.topics().stream()
                    .map(ActivityEventMapper::safeText)
                    .filter(StringUtils::hasText)
                    .findFirst()
                    .ifPresent(topic -> telemetryTags.put("topic", topic));
        }
        telemetryTags.put("eventType", resolveTelemetryEventType(request));
        adminTelemetryService.record("event.synced", "events", sourceId, actorUserId, 1L, telemetryTags);
        if (!publishedManageUpdate) {
            syncStageReminderTasksForSavedEvents(savedDocuments, actorUserId);
        }
        if (definitionChange.changed()) {
            syncStageRuntimeGroupCountsForDefinitions(sourceId, actorUserId);
        }
        boolean ticketingEnabled = existing != null
                && !Boolean.TRUE.equals(existing.getTicketing())
                && Boolean.TRUE.equals(baseRecord.getTicketing());
        if (!publishedManageUpdate || ticketingEnabled) {
            eventParticipationTicketService.syncParticipationTicketsForEvent(sourceId);
            userActivityCountersService.refreshEventCountersForDocuments(savedDocuments);
        }
        notifyParticipantsWhenTicketingEnabled(
                existing,
                baseRecord,
                canonicalMembersSnapshot == null ? syncedMembersSnapshot : canonicalMembersSnapshot,
                actorUserId);
        if (StringUtils.hasText(paymentSessionId)) {
            String bookingStartAtIso = request.nextSlot() != null && StringUtils.hasText(request.nextSlot().startAtIso())
                    ? request.nextSlot().startAtIso()
                    : request.startAtIso();
            String bookingEndAtIso = request.nextSlot() != null && StringUtils.hasText(request.nextSlot().endAtIso())
                    ? request.nextSlot().endAtIso()
                    : request.endAtIso();
            paymentService.recordEventJoin(
                    paymentSessionId,
                    actorUserId,
                    sourceId,
                    paymentSlotId,
                    bookingStartAtIso,
                    bookingEndAtIso,
                    request.pricing() == null ? null : request.pricing().cancellationPolicy());
        }
        return toEventDto(selectSyncedResponseRecord(sourceId, savedDocuments, List.of(), baseRecord), actor);
    }

    private ActivityEvent selectSyncedResponseRecord(
            String sourceId,
            List<ActivityEvent> savedDocuments,
            List<ActivityEvent> refreshedReadModelDocuments,
            ActivityEvent fallback) {
        for (ActivityEvent record : refreshedReadModelDocuments == null ? List.<ActivityEvent>of() : refreshedReadModelDocuments) {
            if (sourceId.equals(normalizeId(record == null ? null : record.getSourceId()))) {
                return record;
            }
        }
        for (ActivityEvent record : savedDocuments == null ? List.<ActivityEvent>of() : savedDocuments) {
            if (sourceId.equals(normalizeId(record == null ? null : record.getSourceId()))) {
                return record;
            }
        }
        return fallback;
    }

    private EventDefinitionChangeSummary eventDefinitionChangeSummary(ActivityEvent previous, ActivityEvent next) {
        if (previous == null || next == null) {
            return new EventDefinitionChangeSummary(false, Set.of(), List.of());
        }
        Set<String> previousSubEventIds = subEventDefinitionIds(previous);
        Set<String> nextSubEventIds = subEventDefinitionIds(next);
        LinkedHashSet<String> removedSubEventIds = new LinkedHashSet<>(previousSubEventIds);
        removedSubEventIds.removeAll(nextSubEventIds);

        List<String> reasons = new ArrayList<>();
        if (!Objects.equals(safeText(previous.getTitle()), safeText(next.getTitle()))
                || !Objects.equals(safeText(previous.getLocation()), safeText(next.getLocation()))
                || normalizeCount(previous.getCapacityMin()) != normalizeCount(next.getCapacityMin())
                || normalizeCount(previous.getCapacityMax()) != normalizeCount(next.getCapacityMax())) {
            reasons.add("details");
        }
        if (!Objects.equals(safeText(previous.getStartAtIso()), safeText(next.getStartAtIso()))
                || !Objects.equals(safeText(previous.getEndAtIso()), safeText(next.getEndAtIso()))
                || !Objects.equals(safeText(previous.getTimeframe()), safeText(next.getTimeframe()))
                || !Objects.equals(
                        normalizeEventFrequency(previous.getFrequency()),
                        normalizeEventFrequency(next.getFrequency()))) {
            reasons.add("schedule");
        }
        if (!Objects.equals(definitionSignature(previous), definitionSignature(next))) {
            reasons.add("sub-events");
        }

        return new EventDefinitionChangeSummary(!reasons.isEmpty(), removedSubEventIds, reasons);
    }

    private Set<String> subEventDefinitionIds(ActivityEvent event) {
        LinkedHashSet<String> ids = new LinkedHashSet<>();
        collectSubEventDefinitionIds(ids, event == null ? null : event.getSubEventDefinitions());
        for (EventSlotTemplateDto template : event == null || event.getSlotTemplates() == null
                ? List.<EventSlotTemplateDto>of()
                : event.getSlotTemplates()) {
            collectSubEventDefinitionIds(ids, template == null ? null : template.subEventDefinitions());
        }
        return ids;
    }

    private void collectSubEventDefinitionIds(Set<String> ids, List<SubEventDefinitionDto> definitions) {
        int index = 0;
        for (SubEventDefinitionDto definition : definitions == null ? List.<SubEventDefinitionDto>of() : definitions) {
            String id = firstNonBlank(definition == null ? null : definition.id(), fallbackSubEventId(index));
            if (StringUtils.hasText(id)) {
                ids.add(id);
            }
            index++;
        }
    }

    private String definitionSignature(ActivityEvent event) {
        if (event == null) {
            return "";
        }
        Map<String, Object> signature = new LinkedHashMap<>();
        signature.put("subEventsEnabled", event.getSubEventsEnabled() == null
                || Boolean.TRUE.equals(event.getSubEventsEnabled()));
        signature.put("subEventDefinitions", event.getSubEventDefinitions() == null ? List.of() : event.getSubEventDefinitions());
        signature.put("slotsEnabled", Boolean.TRUE.equals(event.getSlotsEnabled()));
        signature.put("slotTemplates", event.getSlotTemplates() == null ? List.of() : event.getSlotTemplates());
        signature.put("mode", normalizeEventMode(event.getMode()));
        signature.put("mingleConfiguration", "Mingle".equals(normalizeEventMode(event.getMode()))
                ? normalizeMingleConfiguration(event.getMingleConfiguration())
                : null);
        try {
            return OBJECT_MAPPER.writeValueAsString(signature);
        } catch (Exception ignored) {
            return signature.toString();
        }
    }

    private Set<String> activeSubEventResourceAudienceUserIds(String parentEventId) {
        String normalizedParentEventId = normalizeId(parentEventId);
        if (!StringUtils.hasText(normalizedParentEventId)) {
            return Set.of();
        }
        LinkedHashSet<String> userIds = new LinkedHashSet<>();
        for (ActivitySubEventResource resource : mongoTemplate.find(runtimeOwnerQuery(normalizedParentEventId), ActivitySubEventResource.class)) {
            collectSubEventResourceAudienceUserIds(userIds, resource);
        }
        return userIds;
    }

    private void syncStageRuntimeGroupCountsForDefinitions(String parentEventId, String actorUserId) {
        String normalizedParentEventId = normalizeId(parentEventId);
        if (!StringUtils.hasText(normalizedParentEventId)) {
            return;
        }
        List<ActivitySubEventStageRuntime> stageRuntimeRecords = mongoTemplate.find(
                runtimeOwnerQuery(normalizedParentEventId),
                ActivitySubEventStageRuntime.class);
        if (stageRuntimeRecords == null || stageRuntimeRecords.isEmpty()) {
            return;
        }

        LinkedHashSet<String> ownerIds = new LinkedHashSet<>();
        ownerIds.add(normalizedParentEventId);
        LinkedHashSet<String> groupOwnerIds = new LinkedHashSet<>();
        for (ActivitySubEventStageRuntime record : stageRuntimeRecords) {
            String ownerId = normalizeId(record == null ? null : record.getOwnerId());
            if (StringUtils.hasText(ownerId)) {
                ownerIds.add(ownerId);
            }
            String subEventId = normalizeId(record == null ? null : record.getSubEventId());
            String runtimeRecordId = normalizeId(record == null ? null : record.getId());
            if (StringUtils.hasText(runtimeRecordId)) {
                groupOwnerIds.add(runtimeRecordId);
            }
        }
        if (ownerIds.isEmpty()) {
            return;
        }

        Map<String, ActivityEvent> eventsBySourceId = new LinkedHashMap<>();
        for (ActivityEvent record : computePreferredEventRecords(activityEventsRepository.findBySourceIdIn(ownerIds))) {
            String sourceId = normalizeId(record == null ? null : record.getSourceId());
            if (StringUtils.hasText(sourceId)) {
                eventsBySourceId.put(sourceId, record);
            }
        }

        Map<String, LinkedHashSet<String>> manualGroupIdsByRuntimeId = new LinkedHashMap<>();
        List<ActivitySubEventGroup> manualGroups = groupOwnerIds.isEmpty()
                ? List.of()
                : activitySubEventGroupsRepository.findByOwnerIdInAndStatusNot(groupOwnerIds, RUNTIME_STATUS_DELETED);
        for (ActivitySubEventGroup group : manualGroups == null ? List.<ActivitySubEventGroup>of() : manualGroups) {
            String groupOwnerId = normalizeId(group == null ? null : group.getOwnerId());
            String groupId = normalizeId(group == null ? null : group.getGroupId());
            if (!StringUtils.hasText(groupOwnerId) || !StringUtils.hasText(groupId)) {
                continue;
            }
            manualGroupIdsByRuntimeId
                    .computeIfAbsent(groupOwnerId, ignored -> new LinkedHashSet<>())
                    .add(groupId);
        }

        String nowIso = Instant.now().toString();
        String updatedBy = StringUtils.hasText(normalizeId(actorUserId)) ? normalizeId(actorUserId) : "event-definition-sync";
        List<ActivitySubEventStageRuntime> changed = new ArrayList<>();
        for (ActivitySubEventStageRuntime record : stageRuntimeRecords) {
            if (record == null) { continue; }
            String ownerId = normalizeId(record.getOwnerId());
            String subEventId = normalizeId(record.getSubEventId());
            if (!StringUtils.hasText(ownerId) || !StringUtils.hasText(subEventId)) {
                continue;
            }
            ActivityEvent ownerEvent = eventsBySourceId.get(ownerId);
            ActivityEvent definitionEvent = ownerEvent == null ? eventsBySourceId.get(normalizedParentEventId) : ownerEvent;
            SubEventItem stage = findSubEvent(definitionEvent, subEventId);
            if (stage == null) {
                continue;
            }
            String runtimeId = normalizeId(record.getId());
            int groupsCount = tournamentGroupCount(
                    definitionEvent,
                    stage,
                    manualGroupIdsByRuntimeId.getOrDefault(runtimeId, new LinkedHashSet<>()));
            if (Objects.equals(record.getGroupsCount(), groupsCount)) {
                continue;
            }
            record.setGroupsCount(Math.max(0, groupsCount));
            record.setStatus(StringUtils.hasText(record.getStatus()) ? record.getStatus() : ActivityEvent.STATUS_ACTIVE);
            record.setUpdatedDate(nowIso);
            record.setUpdatedUser(updatedBy);
            changed.add(record);
        }
        if (!changed.isEmpty()) {
            activitySubEventStageRuntimeRepository.saveAll(changed);
        }
    }

    private Set<String> markDeletedRuntimeStateForRemovedDefinitions(
            String parentEventId,
            Set<String> removedSubEventIds,
            String actorUserId) {
        String normalizedParentEventId = normalizeId(parentEventId);
        LinkedHashSet<String> normalizedSubEventIds = removedSubEventIds == null
                ? new LinkedHashSet<>()
                : removedSubEventIds.stream()
                        .map(ActivityEventMapper::normalizeId)
                        .filter(StringUtils::hasText)
                        .collect(LinkedHashSet::new, Set::add, Set::addAll);
        if (!StringUtils.hasText(normalizedParentEventId) || normalizedSubEventIds.isEmpty()) {
            return Set.of();
        }

        String nowIso = Instant.now().toString();
        String updatedBy = StringUtils.hasText(normalizeId(actorUserId)) ? normalizeId(actorUserId) : "event-definition-sync";
        Query resourceQuery = runtimeOwnerQuery(normalizedParentEventId)
                .addCriteria(Criteria.where("subEventId").in(normalizedSubEventIds));
        List<ActivitySubEventResource> resourceRecords = mongoTemplate.find(resourceQuery, ActivitySubEventResource.class);
        LinkedHashSet<String> audienceUserIds = new LinkedHashSet<>();
        for (ActivitySubEventResource record : resourceRecords) {
            collectSubEventResourceAudienceUserIds(audienceUserIds, record);
            record.setStatus(RUNTIME_STATUS_DELETED);
            record.setUpdatedDate(nowIso);
            record.setUpdatedUser(updatedBy);
        }
        if (!resourceRecords.isEmpty()) {
            activitySubEventResourcesRepository.saveAll(resourceRecords);
        }

        Query stageRuntimeQuery = runtimeOwnerQuery(normalizedParentEventId)
                .addCriteria(Criteria.where("subEventId").in(normalizedSubEventIds));
        List<ActivitySubEventStageRuntime> stageRuntimeRecords = mongoTemplate.find(stageRuntimeQuery, ActivitySubEventStageRuntime.class);
        for (ActivitySubEventStageRuntime record : stageRuntimeRecords) {
            record.setStatus(RUNTIME_STATUS_DELETED);
            record.setUpdatedDate(nowIso);
            record.setUpdatedUser(updatedBy);
        }
        if (!stageRuntimeRecords.isEmpty()) {
            activitySubEventStageRuntimeRepository.saveAll(stageRuntimeRecords);
        }

        Set<String> groupOwnerIds = stageRuntimeRecords.stream()
                        .map(record -> normalizeId(record == null ? null : record.getId()))
                        .filter(StringUtils::hasText)
                        .collect(LinkedHashSet::new, Set::add, Set::addAll);
        Query groupQuery = Query.query(Criteria.where("ownerId").in(groupOwnerIds)
                .and("status").ne(RUNTIME_STATUS_DELETED));
        List<ActivitySubEventGroup> groupRecords = mongoTemplate.find(groupQuery, ActivitySubEventGroup.class);
        for (ActivitySubEventGroup record : groupRecords) {
            record.setStatus(RUNTIME_STATUS_DELETED);
            record.setUpdatedDate(nowIso);
            record.setUpdatedUser(updatedBy);
        }
        if (!groupRecords.isEmpty()) {
            activitySubEventGroupsRepository.saveAll(groupRecords);
        }
        return audienceUserIds;
    }

    private Query runtimeOwnerQuery(String parentEventId) {
        String normalizedParentEventId = normalizeId(parentEventId);
        String ownerRegex = "^" + Pattern.quote(normalizedParentEventId) + "($|:)";
        return Query.query(Criteria.where("ownerId").regex(ownerRegex).and("status").ne(RUNTIME_STATUS_DELETED));
    }

    private void collectSubEventResourceAudienceUserIds(Set<String> userIds, ActivitySubEventResource resource) {
        if (userIds == null || resource == null) {
            return;
        }
        addUserId(userIds, resource.getAssetOwnerUserId());
        if (resource.getAssetSettingsByType() != null) {
            for (Map<String, ActivitySubEventResource.SubEventAssignedAssetSettingsRecord> settingsByAssetId
                    : resource.getAssetSettingsByType().values()) {
                for (ActivitySubEventResource.SubEventAssignedAssetSettingsRecord settings
                        : settingsByAssetId == null ? List.<ActivitySubEventResource.SubEventAssignedAssetSettingsRecord>of() : settingsByAssetId.values()) {
                    addUserId(userIds, settings == null ? null : settings.addedByUserId());
                }
            }
        }
        if (resource.getSupplyContributionEntriesByAssetId() != null) {
            for (List<ActivitySubEventResource.SubEventSupplyContributionEntryRecord> entries
                    : resource.getSupplyContributionEntriesByAssetId().values()) {
                for (ActivitySubEventResource.SubEventSupplyContributionEntryRecord entry
                        : entries == null ? List.<ActivitySubEventResource.SubEventSupplyContributionEntryRecord>of() : entries) {
                    addUserId(userIds, entry == null ? null : entry.userId());
                }
            }
        }
    }

    private void scheduleEventDefinitionChangedNotification(
            String sourceId,
            ActivityEvent event,
            EventDefinitionChangeSummary definitionChange,
            Set<String> preChangeAssignedAudienceUserIds,
            Set<String> removedRuntimeAudienceUserIds,
            String actorUserId,
            boolean lifecycleOccurrence) {
        if (definitionChange == null || !definitionChange.changed()) {
            return;
        }
        LinkedHashSet<String> audienceUserIds = new LinkedHashSet<>();
        ActivitiesMembersService.OwnerMembersSnapshot snapshot =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, sourceId);
        if (snapshot != null) {
            audienceUserIds.addAll(snapshot.acceptedMemberUserIds());
            audienceUserIds.addAll(snapshot.pendingMemberUserIds());
            audienceUserIds.addAll(snapshot.invitedMemberUserIds());
            audienceUserIds.addAll(snapshot.pendingRequestMemberUserIds());
        }
        audienceUserIds.addAll(preChangeAssignedAudienceUserIds == null ? Set.of() : preChangeAssignedAudienceUserIds);
        audienceUserIds.addAll(removedRuntimeAudienceUserIds == null ? Set.of() : removedRuntimeAudienceUserIds);
        String normalizedActorUserId = normalizeId(actorUserId);
        audienceUserIds.removeIf(userId ->
                !StringUtils.hasText(safeText(userId))
                        || normalizeId(userId).equals(normalizedActorUserId));
        if (lifecycleOccurrence) {
            scheduledMessageTaskService.scheduleEventLifecycleChanged(
                    sourceId,
                    event == null ? null : event.getTitle(),
                    audienceUserIds,
                    definitionChange.reasons(),
                    actorUserId);
        } else {
            scheduledMessageTaskService.scheduleEventDefinitionChanged(
                    sourceId,
                    event == null ? null : event.getTitle(),
                    audienceUserIds,
                    definitionChange.reasons(),
                    actorUserId);
        }
    }

    private void schedulePublicWatchlistEventChangedNotification(
            String sourceId,
            List<ActivityEvent> updatedRecords,
            Collection<String> reasons,
            String actorUserId) {
        String normalizedSourceId = normalizeId(sourceId);
        if (!StringUtils.hasText(normalizedSourceId) || reasons == null || reasons.isEmpty()) {
            return;
        }
        ActivityEvent event = computePreferredEventRecords(updatedRecords == null ? List.of() : updatedRecords)
                .stream()
                .findFirst()
                .orElseGet(() -> findPreferredEventRecord(normalizedSourceId));
        if (event == null) {
            return;
        }
        ActivitiesMembersService.OwnerMembersSnapshot membershipSnapshot =
                activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, normalizedSourceId);
        LinkedHashSet<String> trackedUserIds = new LinkedHashSet<>();
        if (membershipSnapshot != null) {
            trackedUserIds.addAll(normalizeIds(membershipSnapshot.acceptedMemberUserIds()));
            trackedUserIds.addAll(normalizeIds(membershipSnapshot.pendingMemberUserIds()));
            trackedUserIds.addAll(normalizeIds(membershipSnapshot.invitedMemberUserIds()));
            trackedUserIds.addAll(normalizeIds(membershipSnapshot.pendingRequestMemberUserIds()));
        }
        trackedUserIds.add(normalizeId(actorUserId));
        List<EventWatchSubscription> subscriptions =
                eventWatchSubscriptionsRepository.findByEventId(normalizedSourceId);
        LinkedHashSet<String> watcherUserIds = (subscriptions == null
                ? List.<EventWatchSubscription>of()
                : subscriptions).stream()
                .map(subscription -> normalizeId(subscription == null ? null : subscription.getUserId()))
                .filter(StringUtils::hasText)
                .filter(userId -> !trackedUserIds.contains(userId))
                .filter(userId -> isVisibleToUntrackedViewer(event, userId))
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
        if (watcherUserIds.isEmpty()) {
            return;
        }
        scheduledMessageTaskService.scheduleEventWatchlistDefinitionChanged(
                normalizedSourceId,
                event.getTitle(),
                watcherUserIds,
                reasons,
                actorUserId);
    }

    private List<String> publicWatchlistChangeReasons(
            ActivityEvent previous,
            ActivityEvent next,
            EventDefinitionChangeSummary definitionChange) {
        if (definitionChange == null || !definitionChange.changed()) {
            return List.of();
        }
        boolean publicDetailsChanged = !Objects.equals(
                safeText(previous == null ? null : previous.getTitle()),
                safeText(next == null ? null : next.getTitle()))
                || !Objects.equals(
                        safeText(previous == null ? null : previous.getLocation()),
                        safeText(next == null ? null : next.getLocation()));
        return definitionChange.reasons().stream()
                .filter(reason -> !"details".equals(safeText(reason)) || publicDetailsChanged)
                .toList();
    }

    private void notifyPublishedPendingInvitees(
            List<ActivityEvent> publishedRecords,
            ActivitiesMembersService.OwnerMembersSnapshot membershipSnapshot,
            String actorUserId) {
        if (membershipSnapshot == null) {
            return;
        }
        LinkedHashSet<String> recipients = new LinkedHashSet<>(
                normalizeIds(membershipSnapshot.invitedMemberUserIds()));
        recipients.retainAll(normalizeIds(membershipSnapshot.pendingMemberUserIds()));
        recipients.remove(normalizeId(actorUserId));
        if (recipients.isEmpty()) {
            return;
        }
        ActivityEvent event = computePreferredEventRecords(
                publishedRecords == null ? List.of() : publishedRecords)
                .stream()
                .findFirst()
                .orElse(null);
        eventInviteNotificationService.notifyInvitees(
                event,
                List.copyOf(recipients),
                actorUserId);
    }

    private void addUserId(Set<String> userIds, String userId) {
        String normalizedUserId = normalizeId(userId);
        if (StringUtils.hasText(normalizedUserId)) {
            userIds.add(normalizedUserId);
        }
    }

    private String fallbackSubEventId(int index) {
        return "subevent-" + Math.max(1, index + 1);
    }

    private ViewerContext resolveViewer(String requestedUserId) {
        DiscoveryProfile user = homeUserProfileService.resolveCurrentUser(requestedUserId);
        String userId = user == null ? null : normalizeId(user.getUserId());
        if (!StringUtils.hasText(userId) || user == null) {
            return null;
        }
        int affinity = user.getAffinity() == null ? 0 : Math.max(0, (int) Math.round(user.getAffinity()));
        return new ViewerContext(userId, user, toLocationCoordinatesDto(user.getLocationCoordinates()), affinity);
    }

    private List<ActivityEvent> queryFilteredRecords(ViewerContext viewer, EventsFilterRequestDto request) {
        String filter = request == null ? "active-events" : normalizeActivityListFilter(request.filter());
        String hostingPublicationFilter = request == null ? "all" : normalizeHostingPublicationFilter(request.hostingPublicationFilter());

        List<ActivityEvent> userItems = queryUserRecords(viewer);
        List<ActivityEvent> memberEventItems = userItems.stream()
                .filter(record -> !isViewerAdmin(record, viewer.userId()))
                .filter(record -> !isTrashStatus(record))
                .filter(record -> hasAcceptedParticipation(record, viewer.userId()) || isPendingParticipation(record, viewer.userId()))
                .toList();
        List<ActivityEvent> pendingEventItems = memberEventItems.stream()
                .filter(record -> isPendingParticipation(record, viewer.userId()) || isPendingReviewStatus(record))
                .toList();
        List<ActivityEvent> activeEventItems = memberEventItems.stream()
                .filter(record -> hasAcceptedParticipation(record, viewer.userId()) && !isPendingReviewStatus(record))
                .toList();

        return switch (filter) {
            case "all" -> {
                List<ActivityEvent> directOwnerRecords = currentDirectOwnerRecords(viewer.userId());
                yield uniqueEventRecords(concat(
                        concat(activeEventItems, pendingEventItems),
                        concat(
                                queryInvitationRecords(viewer, directOwnerRecords),
                                queryMyEventRecords(viewer, directOwnerRecords))));
            }
            case "watchlist" -> queryWatchlistRecords(viewer);
            case "pending" -> concat(
                    pendingEventItems,
                    queryMyEventRecords(viewer, currentDirectOwnerRecords(viewer.userId())).stream()
                            .filter(this::isPendingReviewStatus)
                            .toList());
            case "trash" -> userItems.stream()
                    .filter(record -> isTrashStatus(record) || hasDeletedMembership(record, viewer.userId()))
                    .toList();
            default -> activeEventItems;
        };
    }

    private List<ActivityEvent> queryUserRecords(ViewerContext viewer) {
        List<ActivityEvent> allRecords = allEventDocuments(viewer).stream()
                .filter(this::isRootActivityRecord)
                .toList();
        Map<String, ActivityEvent> preferredBySourceId = new LinkedHashMap<>();
        for (ActivityEvent record : computePreferredEventRecords(allRecords)) {
            preferredBySourceId.put(normalizeId(record.getSourceId()), record);
        }

        List<ActivityEvent> directRecords = allRecords.stream()
                .filter(record -> viewer.userId().equals(normalizeId(record.getOwnerUserId())))
                .filter(record -> shouldIncludeUserDirectRecord(record, viewer.userId(), preferredBySourceId.get(normalizeId(record.getSourceId()))))
                .map(record -> buildViewerScopedDirectRecord(viewer.userId(), record))
                .toList();
        Set<String> directSourceIds = directRecords.stream()
                .map(ActivityEvent::getSourceId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);

        List<ActivityEvent> membershipRecords = computePreferredEventRecords(allRecords).stream()
                .filter(record -> !viewer.userId().equals(normalizeId(record.getCreatorUserId())))
                .filter(record -> !Boolean.TRUE.equals(record.getIsTrashed()))
                .filter(record -> !directSourceIds.contains(normalizeId(record.getSourceId())))
                .filter(record -> hasTrackedUserParticipation(record, viewer.userId()))
                .map(record -> buildMembershipProjection(viewer.userId(), record))
                .toList();

        return concat(directRecords, membershipRecords);
    }

    private List<ActivityEvent> queryWatchlistRecords(ViewerContext viewer) {
        if (viewer == null || !StringUtils.hasText(viewer.userId())) {
            return List.of();
        }
        Set<String> watchedSourceIds = watchedEventSourceIds(viewer.userId());
        if (watchedSourceIds.isEmpty()) {
            return List.of();
        }
        EventQueryContext context = ACTIVE_CONTEXT.get();
        List<ActivityEvent> records = context == null
                ? loadEventListCardDocumentsBySourceIds(watchedSourceIds)
                : context.allEvents();
        List<ActivityEvent> visibleWatchedRecords = records.stream()
                .filter(record -> watchedSourceIds.contains(normalizeId(record.getSourceId())))
                .filter(this::isRootActivityRecord)
                .filter(record -> !isTrashStatus(record))
                .filter(record -> isVisibleToUntrackedViewer(record, viewer.userId()))
                .toList();
        return computePreferredEventRecords(visibleWatchedRecords).stream()
                .map(this::cloneDocument)
                .toList();
    }

    private Set<String> watchedEventSourceIds(String userId) {
        String normalizedUserId = normalizeId(userId);
        if (!StringUtils.hasText(normalizedUserId)) {
            return Set.of();
        }
        return eventWatchSubscriptionsRepository.findByUserIdOrderByUpdatedDateDesc(normalizedUserId).stream()
                .map(subscription -> normalizeId(subscription == null ? null : subscription.getEventId()))
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
    }

    private ActivityEvent buildViewerScopedDirectRecord(String viewerUserId, ActivityEvent record) {
        if (record == null) {
            return null;
        }
        if (viewerUserId.equals(normalizeId(record.getCreatorUserId())) || isViewerAdmin(record, viewerUserId)) {
            return cloneDocument(record);
        }
        return buildMembershipProjection(viewerUserId, record);
    }

    private EventsExplorePageDto pageDirectFilteredRecords(
            ViewerContext viewer,
            String filter,
            String hostingPublicationFilter,
            EventsFilterRequestDto request) {
        String secondaryFilter = normalizeActivitiesSecondaryFilter(request == null ? null : request.secondaryFilter());
        String view = normalizeActivitiesView(request == null ? null : request.view());
        String sort = normalizeActivitiesSort(request == null ? null : request.sort(), view, secondaryFilter);
        Integer requestedLimit = request == null ? null : request.limit();
        int limit = normalizeLimit(requestedLimit, 10);

        List<EventProjection> sorted = queryDirectFilteredRecords(viewer, filter, hostingPublicationFilter).stream()
                .map(record -> toSortProjection(record, viewer))
                .filter(Objects::nonNull)
                .filter(projection -> matchesActivitiesSecondaryFilter(projection, secondaryFilter))
                .filter(projection -> matchesActivitiesCalendarRange(projection, request, view))
                .sorted((left, right) -> compareActivitiesProjection(left, right, sort, view, secondaryFilter))
                .toList();

        if ("week".equals(view) || "month".equals(view)) {
            return new EventsExplorePageDto(
                    toHydratedEventDtos(viewer, sorted.stream().map(EventProjection::record).toList()),
                    sorted.size(),
                    null);
        }

        String cursor = request == null ? null : request.cursor();
        int startIndex = resolveCursorStartIndex(sorted, cursor);
        int endIndex = Math.min(sorted.size(), startIndex + limit);
        List<EventProjection> pageProjections = sorted.subList(startIndex, endIndex);
        List<EventDto> records = toHydratedEventDtos(viewer, pageProjections.stream()
                .map(EventProjection::record)
                .toList());
        String nextCursor = endIndex < sorted.size() && !pageProjections.isEmpty()
                ? serializeCursorId(pageProjections.get(pageProjections.size() - 1).record().getSourceId())
                : null;
        return new EventsExplorePageDto(records, sorted.size(), nextCursor);
    }

    private List<EventDto> toHydratedEventDtos(ViewerContext viewer, List<ActivityEvent> projectedRecords) {
        List<ActivityEvent> hydratedRecords = hydratePageRecords(viewer, projectedRecords);
        if (hydratedRecords.isEmpty()) {
            return List.of();
        }
        EventQueryContext current = ACTIVE_CONTEXT.get();
        CheckoutBaskets.CheckoutCardStates checkoutStates = current != null
                && current.checkoutResultStatesBySourceId() != null
                && !current.checkoutResultStatesBySourceId().isEmpty()
                        ? new CheckoutBaskets.CheckoutCardStates(current.checkoutResultStatesBySourceId(),
                                current.checkoutPendingReasonsBySourceId())
                        : checkoutCardStates(viewer == null ? null : viewer.userId(), hydratedRecords);
        Map<String, String> checkoutResultStatesBySourceId = checkoutStates.resultStates();
        EventQueryContext pageContext = new EventQueryContext(
                hydratedRecords,
                hydratedRecords,
                resolveHydratedPageSnapshots(current, hydratedRecords),
                current == null ? Set.of() : current.trackedEventSourceIds(),
                current == null ? Map.of() : current.trackedEventStatusesBySourceId(),
                checkoutResultStatesBySourceId,
                current == null ? Set.of() : current.pendingPaymentEventSourceIds(),
                current == null ? Map.of() : current.edgeWeightsByPairKey(),
                creatorAvatarUrlsByUserId(hydratedRecords),
                resourcePendingReadBySourceId(hydratedRecords, viewer == null ? null : viewer.userId()),
                current == null ? Set.of() : current.watchedEventSourceIds())
                .withCheckoutPendingReasons(checkoutStates.pendingReasons());
        return withEventQueryContext(pageContext, () -> hydratedRecords.stream()
                .map(record -> toEventDto(record, viewer, checkoutResultStatesBySourceId))
                .filter(Objects::nonNull)
                .toList());
    }

    private Map<String, String> creatorAvatarUrlsByUserId(Collection<ActivityEvent> records) {
        List<String> creatorUserIds = (records == null ? List.<ActivityEvent>of() : records).stream()
                .filter(Objects::nonNull)
                .map(record -> firstNonBlank(record.getOrganizerUserId(), record.getCreatorUserId()))
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .distinct()
                .toList();
        if (creatorUserIds.isEmpty()) {
            return Map.of();
        }
        Map<String, String> avatarUrlsByUserId = new LinkedHashMap<>();
        for (DiscoveryProfile user : usersRepository.findByUserIdIn(creatorUserIds)) {
            String userId = normalizeId(user == null ? null : user.getUserId());
            String avatarUrl = firstUserImageUrl(user);
            if (StringUtils.hasText(userId) && StringUtils.hasText(avatarUrl)) {
                avatarUrlsByUserId.put(userId, avatarUrl);
            }
        }
        return avatarUrlsByUserId;
    }

    private String firstUserImageUrl(DiscoveryProfile user) {
        if (user == null || user.getImages() == null) {
            return "";
        }
        return user.getImages().stream()
                .map(ActivityEventMapper::safeText)
                .filter(StringUtils::hasText)
                .findFirst()
                .orElse("");
    }

    private CheckoutBaskets.CheckoutCardStates checkoutCardStates(
            String userId,
            List<ActivityEvent> records) {
        String normalizedUserId = normalizeId(userId);
        if (!StringUtils.hasText(normalizedUserId) || records == null || records.isEmpty()) {
            return new CheckoutBaskets.CheckoutCardStates(Map.of(), Map.of());
        }
        List<String> sourceIds = records.stream()
                .map(ActivityEvent::getSourceId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .distinct()
                .toList();
        return eventCheckoutBasketService.loadCardStatesByEvent(normalizedUserId, sourceIds);
    }

    private Map<String, ActivitiesMembersService.OwnerMembersSnapshot> resolveHydratedPageSnapshots(
            EventQueryContext current,
            List<ActivityEvent> hydratedRecords) {
        if (hydratedRecords == null || hydratedRecords.isEmpty()) {
            return Map.of();
        }
        if (current == null) {
            return buildMemberSnapshotMap(hydratedRecords);
        }
        return current.snapshotsBySourceId() == null ? Map.of() : current.snapshotsBySourceId();
    }

    private List<ActivityEvent> hydratePageRecords(ViewerContext viewer, List<ActivityEvent> projectedRecords) {
        if (projectedRecords == null || projectedRecords.isEmpty()) {
            return List.of();
        }
        List<String> sourceIds = projectedRecords.stream()
                .map(ActivityEvent::getSourceId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .distinct()
                .toList();
        List<ActivityEvent> fullDocuments = loadEventDocumentsBySourceIds(sourceIds);
        Map<String, ActivityEvent> fullByDocumentId = new LinkedHashMap<>();
        for (ActivityEvent document : fullDocuments) {
            String documentId = normalizeId(document == null ? null : document.getId());
            if (StringUtils.hasText(documentId)) {
                fullByDocumentId.put(documentId, document);
            }
        }
        Map<String, ActivityEvent> preferredBySourceId = new LinkedHashMap<>();
        for (ActivityEvent document : computePreferredEventRecords(fullDocuments)) {
            String sourceId = normalizeId(document == null ? null : document.getSourceId());
            if (StringUtils.hasText(sourceId)) {
                preferredBySourceId.put(sourceId, document);
            }
        }

        List<ActivityEvent> hydrated = new ArrayList<>();
        for (ActivityEvent projected : projectedRecords) {
            if (projected == null) {
                continue;
            }
            String documentId = normalizeId(projected.getId());
            String sourceId = normalizeId(projected.getSourceId());
            ActivityEvent full = StringUtils.hasText(documentId) ? fullByDocumentId.get(documentId) : null;
            if (full == null && StringUtils.hasText(sourceId)) {
                full = preferredBySourceId.get(sourceId);
            }
            hydrated.add(applyPageProjection(viewer, projected, full == null ? projected : full));
        }
        return hydrated;
    }

    private ActivityEvent applyPageProjection(ViewerContext viewer, ActivityEvent projection, ActivityEvent fullRecord) {
        ActivityEvent hydrated = cloneDocument(fullRecord == null ? projection : fullRecord);
        String projectedOwnerUserId = normalizeId(projection == null ? null : projection.getOwnerUserId());
        if (StringUtils.hasText(projectedOwnerUserId)
                && !projectedOwnerUserId.equals(normalizeId(hydrated.getOwnerUserId()))) {
            return buildMembershipProjection(projectedOwnerUserId, hydrated);
        }
        return hydrated;
    }

    private EventListPageDto pageEventListRecords(
            ViewerContext viewer,
            List<ActivityEvent> records,
            EventsFilterRequestDto request) {
        String secondaryFilter = normalizeActivitiesSecondaryFilter(request == null ? null : request.secondaryFilter());
        String view = normalizeActivitiesView(request == null ? null : request.view());
        String sort = normalizeActivitiesSort(request == null ? null : request.sort(), view, secondaryFilter);
        Integer requestedLimit = request == null ? null : request.limit();
        int limit = normalizeLimit(requestedLimit, 10);

        List<EventProjection> sorted = (records == null ? List.<ActivityEvent>of() : records).stream()
                .filter(record -> request == null || !StringUtils.hasText(request.campaignId()) || request.campaignId().equals(record.getCampaignId()))
                .map(record -> toSortProjection(record, viewer))
                .filter(Objects::nonNull)
                .filter(projection -> matchesActivitiesSecondaryFilter(projection, secondaryFilter))
                .filter(projection -> matchesActivitiesCalendarRange(projection, request, view))
                .sorted((left, right) -> compareActivitiesProjection(left, right, sort, view, secondaryFilter))
                .toList();

        if ("week".equals(view) || "month".equals(view)) {
            List<ActivityEvent> pageSourceRecords = sorted.stream()
                    .map(EventProjection::record)
                    .toList();
            List<EventDto> details = toHydratedEventDtos(viewer, pageSourceRecords);
            List<EventDto> pageRecords = toEventListCards(viewer, pageSourceRecords, details);
            return new EventListPageDto(
                    pageRecords,
                    sorted.size(),
                    null,
                    details);
        }

        String cursor = request == null ? null : request.cursor();
        int startIndex = resolveCursorStartIndex(sorted, cursor);
        int endIndex = Math.min(sorted.size(), startIndex + limit);
        List<EventProjection> pageProjections = sorted.subList(startIndex, endIndex);
        List<ActivityEvent> pageSourceRecords = pageProjections.stream()
                .map(EventProjection::record)
                .toList();
        List<EventDto> details = toHydratedEventDtos(viewer, pageSourceRecords);
        List<EventDto> pageRecords = toEventListCards(viewer, pageSourceRecords, details);
        String nextCursor = endIndex < sorted.size() && !pageProjections.isEmpty()
                ? serializeCursorId(pageProjections.get(pageProjections.size() - 1).record().getSourceId())
                : null;
        return new EventListPageDto(
                pageRecords,
                sorted.size(),
                nextCursor,
                details);
    }

    private List<EventDto> toEventListCards(ViewerContext viewer, List<ActivityEvent> records, List<EventDto> details) {
        Map<String, String> pendingReasons = new LinkedHashMap<>();
        for (EventDto detail : details) {
            if (StringUtils.hasText(detail.pendingReason())) pendingReasons.put(detail.id(), detail.pendingReason());
        }
        return records.stream().map(record -> activityEventMapper.toDto(record,
                eventDtoMappingContext(viewer, record).withCheckoutPendingReasons(pendingReasons)))
                .filter(Objects::nonNull).toList();
    }

    private boolean needsActivitiesAffinityEdges(EventsFilterRequestDto request) {
        return "relevant".equals(normalizeActivitiesSecondaryFilter(request == null ? null : request.secondaryFilter()));
    }

    private boolean usesDirectOwnerListFilter(String filter) {
        return "invitations".equals(filter)
                || "my-events".equals(filter)
                || "drafts".equals(filter)
                || "trash".equals(filter);
    }

    private List<ActivityEvent> queryDirectFilteredRecords(
            ViewerContext viewer,
            String filter,
            String hostingPublicationFilter) {
        if (viewer == null || !StringUtils.hasText(viewer.userId())) {
            return List.of();
        }

        List<ActivityEvent> directOwnerRecords = currentDirectOwnerRecords(viewer.userId());

        return switch (filter) {
            case "invitations" -> queryInvitationRecords(viewer, directOwnerRecords);
            case "my-events" -> {
                List<ActivityEvent> myEvents = queryMyEventRecords(viewer, directOwnerRecords);
                yield "drafts".equals(hostingPublicationFilter)
                        ? myEvents.stream().filter(record -> Boolean.FALSE.equals(record.getPublished())).toList()
                        : myEvents;
            }
            case "drafts" -> queryMyEventRecords(viewer, directOwnerRecords).stream()
                    .filter(record -> Boolean.FALSE.equals(record.getPublished()))
                    .toList();
            case "pending" -> queryMyEventRecords(viewer, directOwnerRecords).stream()
                    .filter(this::isPendingReviewStatus)
                    .toList();
            case "trash" -> directOwnerRecords.stream()
                    .filter(this::isTrashStatus)
                    .sorted(directRecordComparator())
                    .toList();
            default -> List.of();
        };
    }

    private List<ActivityEvent> queryDirectOwnerRecords(String ownerUserId) {
        return activityEventsRepository.findAdminVisibleEvents(ownerUserId).stream()
                .filter(Objects::nonNull)
                .filter(record -> StringUtils.hasText(normalizeId(record.getSourceId())))
                .map(this::cloneDocument)
                .peek(ActivityEvent::normalizeLifecycleState)
                .sorted(directRecordComparator())
                .toList();
    }

    private List<ActivityEvent> queryDirectOwnerListCardRecords(String ownerUserId) {
        String normalizedOwnerUserId = normalizeId(ownerUserId);
        if (!StringUtils.hasText(normalizedOwnerUserId)) {
            return List.of();
        }
        Query query = new Query(new Criteria().orOperator(
                Criteria.where("ownerUserId").is(normalizedOwnerUserId),
                Criteria.where("admins").is(normalizedOwnerUserId)));
        query.addCriteria(Criteria.where("sourceId").exists(true).ne(""));
        query.addCriteria(Criteria.where("generated").ne(true));
        query.with(Sort.by(Sort.Direction.ASC, "startAtIso", "sourceId"));
        includeEventListCardFields(query);
        query.fields().include("workspaceGroupId");
        return mongoTemplate.find(query, ActivityEvent.class).stream()
                .filter(Objects::nonNull)
                .filter(record -> StringUtils.hasText(normalizeId(record.getSourceId())))
                .map(this::cloneDocument)
                .peek(ActivityEvent::normalizeLifecycleState)
                .sorted(directRecordComparator())
                .toList();
    }

    private List<ActivityEvent> currentDirectOwnerRecords(String ownerUserId) {
        EventQueryContext ctx = ACTIVE_CONTEXT.get();
        if (ctx != null) {
            return ctx.allEvents().stream()
                    .filter(record -> ownerUserId.equals(normalizeId(record == null ? null : record.getOwnerUserId()))
                            || normalizeIds(record == null ? null : record.getAdmins()).contains(ownerUserId))
                    .filter(record -> StringUtils.hasText(normalizeId(record == null ? null : record.getSourceId())))
                    .map(this::cloneDocument)
                    .peek(ActivityEvent::normalizeLifecycleState)
                    .sorted(directRecordComparator())
                    .toList();
        }
        return queryDirectOwnerRecords(ownerUserId);
    }

    private List<ActivityEvent> queryCanonicalExploreRecords() {
        return mongoTemplate.find(new Query(Criteria.where("status").is(ActivityEvent.STATUS_ACTIVE)
                .and("generated").ne(true).and("workspaceGroupId").is(WorkspaceContext.currentGroupId())), ActivityEvent.class).stream()
                .filter(Objects::nonNull)
                .filter(record -> StringUtils.hasText(normalizeId(record.getSourceId())))
                .map(this::cloneDocument)
                .peek(ActivityEvent::normalizeLifecycleState)
                .filter(this::isCanonicalExploreRecord)
                .toList();
    }

    private List<ActivityEvent> queryCanonicalExplorePageRecords() {
        Query query = new Query(Criteria.where("status").is(ActivityEvent.STATUS_ACTIVE)
                .and("generated").ne(true)
                .and("sourceId").exists(true).ne("").and("workspaceGroupId").is(WorkspaceContext.currentGroupId()));
        query.with(Sort.by(Sort.Direction.ASC, "startAtIso", "sourceId"));
        includeEventExplorePageFields(query);
        return mongoTemplate.find(query, ActivityEvent.class).stream()
                .filter(Objects::nonNull)
                .filter(record -> StringUtils.hasText(normalizeId(record.getSourceId())))
                .map(this::cloneDocument)
                .peek(ActivityEvent::normalizeLifecycleState)
                .filter(this::isCanonicalExploreRecord)
                .toList();
    }

    private void includeEventExplorePageFields(Query query) {
        includeEventListCardFields(query);
        query.fields().include("workspaceGroupId");
        query.fields()
                .include("creatorGender")
                .include("blindMode")
                .include("sourceLink")
                .include("autoInviter")
                .include("frequency")
                .include("pricing")
                .include("slotsEnabled")
                .include("subEventsEnabled")
                .include("upcomingSlots")
                .include("mode");
    }

    private List<ActivityEvent> queryInvitationRecords(
            ViewerContext viewer,
            List<ActivityEvent> directOwnerRecords) {
        if (viewer == null || !StringUtils.hasText(viewer.userId())) {
            return List.of();
        }
        Set<String> scopedTrashSourceIds = (directOwnerRecords == null ? List.<ActivityEvent>of() : directOwnerRecords).stream()
                .filter(this::isTrashStatus)
                .map(ActivityEvent::getSourceId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
        LinkedHashMap<String, ActivityEvent> invitationRecordsBySourceId = new LinkedHashMap<>();
        for (ActivityEvent record : activityEventsRepository.findActiveInvitationEvents(viewer.userId())) {
            if (record == null) { continue; }
            String sourceId = normalizeId(record.getSourceId());
            if (!StringUtils.hasText(sourceId)
                    || scopedTrashSourceIds.contains(sourceId)
                    || !ActivityEvent.STATUS_ACTIVE.equals(safeText(record.getStatus()))
                    || isTrashStatus(record)
                    || !hasInvitationMembership(record, viewer.userId())) {
                continue;
            }
            ActivityEvent projection = cloneDocument(record);
            projection.setOwnerUserId(viewer.userId());
            projection.setAdmins(resolveAdminUserIds(record));
            projection.normalizeLifecycleState();
            invitationRecordsBySourceId.put(sourceId, projection);
        }
        return new ArrayList<>(invitationRecordsBySourceId.values()).stream()
                .sorted(directRecordComparator())
                .toList();
    }

    private List<ActivityEvent> queryMyEventRecords(ViewerContext viewer, List<ActivityEvent> directOwnerRecords) {
        LinkedHashMap<String, ActivityEvent> myEventRecordsBySourceId = new LinkedHashMap<>();
        for (ActivityEvent record : directOwnerRecords) {
            if (isTrashStatus(record)) {
                continue;
            }
            if (isViewerAdmin(record, viewer.userId())) {
                myEventRecordsBySourceId.putIfAbsent(normalizeId(record.getSourceId()), buildHostingProjection(viewer.userId(), record));
            }
        }
        return new ArrayList<>(myEventRecordsBySourceId.values()).stream()
                .sorted(directRecordComparator())
                .toList();
    }

    private ActivityEvent buildHostingProjection(String viewerUserId, ActivityEvent source) {
        ActivityEvent projection = cloneDocument(source);
        String sourceStatus = safeText(source.getStatus());
        if (!StringUtils.hasText(sourceStatus) || ActivityEvent.STATUS_ACTIVE.equals(sourceStatus)) {
            sourceStatus = Boolean.TRUE.equals(source.getPublished()) ? ActivityEvent.STATUS_ACTIVE : ActivityEvent.STATUS_DRAFT;
        }
        projection.setOwnerUserId(viewerUserId);
        projection.setStatus(sourceStatus);
        projection.setAdmins(resolveAdminUserIds(source));
        projection.normalizeLifecycleState();
        return projection;
    }

    private Comparator<ActivityEvent> directRecordComparator() {
        return Comparator.comparing((ActivityEvent record) -> toSortableDate(record == null ? null : record.getStartAtIso()))
                .thenComparing(record -> normalizeId(record == null ? null : record.getSourceId()), Comparator.nullsLast(String::compareTo));
    }

    private List<ActivityEvent> computePreferredEventRecords(List<ActivityEvent> records) {
        Map<String, ActivityEvent> preferred = new LinkedHashMap<>();
        for (ActivityEvent record : records) {
            if (record == null) {
                continue;
            }
            String sourceId = normalizeId(record.getSourceId());
            if (!StringUtils.hasText(sourceId)) {
                continue;
            }
            ActivityEvent current = preferred.get(sourceId);
            if (current == null || shouldPreferRecord(record, current)) {
                preferred.put(sourceId, record);
            }
        }
        return new ArrayList<>(preferred.values());
    }

    private boolean shouldPreferRecord(ActivityEvent next, ActivityEvent current) {
        boolean nextCanonical = isCanonicalOwnerRecord(next);
        boolean currentCanonical = isCanonicalOwnerRecord(current);
        if (nextCanonical != currentCanonical) {
            return nextCanonical;
        }
        boolean nextTrashed = isTrashStatus(next);
        boolean currentTrashed = isTrashStatus(current);
        if (nextTrashed != currentTrashed) {
            return !nextTrashed;
        }
        return normalizeCount(next.getAcceptedMembers()) >= normalizeCount(current.getAcceptedMembers());
    }

    private boolean isCanonicalOwnerRecord(ActivityEvent record) {
        String ownerUserId = normalizeId(record == null ? null : record.getOwnerUserId());
        return record != null && StringUtils.hasText(ownerUserId)
                && ownerUserId.equals(normalizeId(record.getCreatorUserId()));
    }

    private boolean shouldIncludeUserDirectRecord(ActivityEvent record, String userId, ActivityEvent preferredRecord) {
        if (record == null) {
            return false;
        }
        if (userId.equals(normalizeId(record.getOwnerUserId())) && isTrashStatus(record)) {
            return true;
        }
        if (userId.equals(normalizeId(record.getCreatorUserId())) || isViewerAdmin(record, userId)) {
            return true;
        }
        return hasTrackedUserParticipation(preferredRecord == null ? record : preferredRecord, userId);
    }

    private boolean isPendingReviewStatus(ActivityEvent record) {
        String status = safeText(record == null ? null : record.getStatus());
        return ActivityEvent.STATUS_UNDER_REVIEW.equals(status) || ActivityEvent.STATUS_BLOCKED.equals(status);
    }

    private boolean isTrashStatus(ActivityEvent record) {
        if (Boolean.TRUE.equals(record == null ? null : record.getIsTrashed())) {
            return true;
        }
        String status = safeText(record == null ? null : record.getStatus());
        return ActivityEvent.STATUS_TRASHED.equals(status);
    }

    private boolean hasDeletedMembership(ActivityEvent record, String userId) {
        String normalizedUserId = normalizeId(userId);
        String sourceId = normalizeId(record == null ? null : record.getSourceId());
        if (!StringUtils.hasText(normalizedUserId) || !StringUtils.hasText(sourceId)) {
            return false;
        }
        EventQueryContext ctx = ACTIVE_CONTEXT.get();
        if (ctx != null) {
            return MEMBER_STATUS_DELETED.equals(
                    safeText(ctx.trackedEventStatusesBySourceId().get(sourceId)));
        }
        return MEMBER_STATUS_DELETED.equals(eventMembershipStatusForUser(sourceId, normalizedUserId));
    }

    private String eventMembershipStatusForUser(String sourceId, String userId) {
        String normalizedSourceId = normalizeId(sourceId);
        String normalizedUserId = normalizeId(userId);
        if (!StringUtils.hasText(normalizedSourceId) || !StringUtils.hasText(normalizedUserId)) {
            return "";
        }
        return activityMembersRepository.findByOwnerTypeAndOwnerIdAndUserId(OWNER_TYPE_EVENT, normalizedSourceId, normalizedUserId)
                .map(ActivityMember::getStatus)
                .map(ActivityEventMapper::safeText)
                .orElse("");
    }

    private ActivityEvent buildMembershipProjection(String ownerUserId, ActivityEvent record) {
        ActivityEvent projection = cloneDocument(record);
        projection.setOwnerUserId(ownerUserId);
        projection.setAdmins(resolveAdminUserIds(record));
        projection.normalizeLifecycleState();
        return projection;
    }

    private List<ActivityEvent> computeExploreRecords(ViewerContext viewer) {
        return computeExploreRecords(viewer, false);
    }

    private List<ActivityEvent> computeExploreRecords(ViewerContext viewer, boolean includeTracked) {
        Map<String, ActivityEvent> preferredByEventId = new LinkedHashMap<>();
        for (ActivityEvent record : allEventDocuments(viewer)) {
            if (!shouldIncludeExploreRecord(record, viewer.userId(), includeTracked)) {
                continue;
            }
            String sourceId = normalizeId(record.getSourceId());
            ActivityEvent current = preferredByEventId.get(sourceId);
            if (current == null || shouldPreferExploreRecord(record, current)) {
                preferredByEventId.put(sourceId, record);
            }
        }
        return preferredByEventId.values().stream()
                .map(this::cloneDocument)
                .toList();
    }

    private boolean shouldIncludeExploreRecord(ActivityEvent record, String activeUserId) {
        return shouldIncludeExploreRecord(record, activeUserId, false);
    }

    private boolean shouldIncludeExploreRecord(ActivityEvent record, String activeUserId, boolean includeTracked) {
        if (record == null || !isCanonicalExploreRecord(record)) {
            return false;
        }
        if (!Boolean.TRUE.equals(record.getPublished())) {
            return false;
        }
        if (activeUserId.equals(normalizeId(record.getCreatorUserId()))) {
            return false;
        }
        if (!includeTracked && hasTrackedUserParticipation(record, activeUserId) && !hasVisibleCheckoutBasket(record)) {
            return false;
        }
        return isVisibleToUntrackedViewer(record, activeUserId);
    }

    private boolean canViewerLoadEventDetail(ActivityEvent record, String viewerUserId) {
        if (record == null || !WorkspaceContext.allows(record.getWorkspaceGroupId()) || !StringUtils.hasText(viewerUserId)) {
            return false;
        }
        if (isViewerAdmin(record, viewerUserId) || hasTrackedUserParticipation(record, viewerUserId)) {
            return true;
        }
        return isVisibleToUntrackedViewer(record, viewerUserId);
    }

    private boolean isVisibleToUntrackedViewer(ActivityEvent record, String activeUserId) {
        if (!StringUtils.hasText(activeUserId) || !WorkspaceContext.allows(record.getWorkspaceGroupId()) || !isCanonicalExploreRecord(record)) {
            return false;
        }
        String visibility = safeText(record.getVisibility());
        if ("Invitation only".equals(visibility)) {
            return false;
        }
        return !"Friends only".equals(visibility) || isFriendOfActiveUser(normalizeId(record.getCreatorUserId()), activeUserId);
    }

    private boolean isCanonicalExploreRecord(ActivityEvent record) {
        if (record == null) {
            return false;
        }
        if (!isRootActivityRecord(record)) {
            return false;
        }
        if (Boolean.TRUE.equals(record.getIsTrashed())) {
            return false;
        }
        if (!Boolean.TRUE.equals(record.getPublished())) {
            return false;
        }
        return StringUtils.hasText(normalizeId(record.getSourceId()));
    }

    private boolean shouldPreferExploreRecord(ActivityEvent next, ActivityEvent current) {
        if (!Objects.equals(next.getPublished(), current.getPublished())) {
            return Boolean.TRUE.equals(next.getPublished());
        }
        return normalizeCount(next.getActivity()) >= normalizeCount(current.getActivity());
    }

    private EventProjection toSortProjection(ActivityEvent record, ViewerContext viewer) {
        if (record == null) {
            return null;
        }
        long startAtMs = toSortableDate(record.getStartAtIso());
        long endAtMs = toSortableDate(record.getEndAtIso());
        if (endAtMs <= 0L) {
            endAtMs = startAtMs;
        }
        Integer distanceMetersExact = resolveDistanceMetersExact(viewer == null ? null : viewer.locationCoordinates(), record);
        int affinityGap = Math.abs(Math.max(0, normalizeCount(record.getAffinity()))
                - (viewer == null ? 0 : viewer.affinity()));
        return new EventProjection(
                record,
                null,
                distanceMetersExact == null ? Integer.MAX_VALUE : distanceMetersExact,
                Math.max(0d, safeDouble(record.getBoost())),
                startAtMs,
                endAtMs,
                dateOnly(startAtMs),
                boostAffinityRank(record, viewer, affinityGap),
                affinityGap,
                -Math.max(0, (int) Math.round(safeDouble(record.getRating()) * 100d)),
                endAtMs < System.currentTimeMillis());
    }

    private long boostAffinityRank(ActivityEvent record, ViewerContext viewer, int affinityGap) {
        double score = boostAffinityScore(record, viewer, affinityGap);
        return -Math.round(score * 1_000_000d);
    }

    private double boostAffinityScore(ActivityEvent record, ViewerContext viewer, int affinityGap) {
        double boost = safeDouble(record == null ? null : record.getBoost());
        return boost + ownerConnectionBoost(record, viewer) - (Math.max(0, affinityGap) / AFFINITY_DISTANCE_BOOST_SCALE);
    }

    private double ownerConnectionBoost(ActivityEvent record, ViewerContext viewer) {
        String viewerUserId = normalizeId(viewer == null ? null : viewer.userId());
        String ownerUserId = resolveEventOwnerUserId(record);
        if (!StringUtils.hasText(viewerUserId) || !StringUtils.hasText(ownerUserId)) {
            return 0d;
        }
        if (viewerUserId.equals(ownerUserId)) {
            return 100d;
        }
        EventQueryContext ctx = ACTIVE_CONTEXT.get();
        double knownEdgeWeight = edgeWeight(
                viewerUserId,
                ownerUserId,
                ctx == null ? Map.of() : ctx.edgeWeightsByPairKey());
        if (knownEdgeWeight > 0d) {
            return knownEdgeWeight * 100d;
        }
        return 0d;
    }

    private boolean matchesActivitiesSecondaryFilter(EventProjection projection, String secondaryFilter) {
        if (projection == null) {
            return false;
        }
        return switch (secondaryFilter) {
            case "past" -> projection.past();
            case "recent", "relevant" -> !projection.past();
            default -> true;
        };
    }

    private boolean matchesActivitiesCalendarRange(
            EventProjection projection,
            EventsFilterRequestDto request,
            String view) {
        if (projection == null || (!"week".equals(view) && !"month".equals(view))) {
            return true;
        }
        long rangeStartMs = toCalendarRangeBoundary(request == null ? null : request.rangeStart(), false);
        long rangeEndMs = toCalendarRangeBoundary(request == null ? null : request.rangeEnd(), true);
        if (rangeStartMs <= 0L || rangeEndMs <= 0L || rangeStartMs > rangeEndMs) {
            return true;
        }
        return projection.startAtMs() <= rangeEndMs && projection.endAtMs() >= rangeStartMs;
    }

    private long toCalendarRangeBoundary(String value, boolean endOfDay) {
        long parsed = toSortableDate(value);
        if (parsed <= 0L || !StringUtils.hasText(value) || !value.trim().matches("\\d{4}-\\d{2}-\\d{2}")) {
            return parsed;
        }
        return endOfDay ? parsed + ChronoUnit.DAYS.getDuration().toMillis() - 1L : parsed;
    }

    private EventDto toEventDto(ActivityEvent record, ViewerContext viewer) {
        return toEventDto(record, viewer, Map.of());
    }

    private EventDto toEventDto(
            ActivityEvent record,
            ViewerContext viewer,
            Map<String, String> checkoutResultStatesBySourceId) {
        return activityEventMapper.toDto(record, eventDtoMappingContext(viewer, record, checkoutResultStatesBySourceId));
    }

    private ActivityEventMapper.MappingContext eventDtoMappingContext(
            ViewerContext viewer,
            ActivityEvent record) {
        return eventDtoMappingContext(viewer, record, Map.of());
    }

    private ActivityEventMapper.MappingContext eventDtoMappingContext(
            ViewerContext viewer,
            ActivityEvent record,
            Map<String, String> checkoutResultStatesBySourceId) {
        EventQueryContext ctx = ACTIVE_CONTEXT.get();
        Map<String, ActivitiesMembersService.OwnerMembersSnapshot> snapshotsBySourceId =
                ctx == null ? singleRecordSnapshot(record) : ctx.snapshotsBySourceId();
        Map<String, String> effectiveCheckoutResultStatesBySourceId =
                (checkoutResultStatesBySourceId == null || checkoutResultStatesBySourceId.isEmpty()) && ctx != null
                        ? ctx.checkoutResultStatesBySourceId()
                        : checkoutResultStatesBySourceId;
        return new ActivityEventMapper.MappingContext(
                viewer == null ? null : viewer.locationCoordinates(),
                snapshotsBySourceId,
                effectiveCheckoutResultStatesBySourceId,
                ctx == null ? Map.of() : ctx.creatorAvatarUrlsByUserId(),
                ctx == null ? Map.of() : ctx.trackedEventStatusesBySourceId(),
                viewer == null ? null : viewer.userId(),
                ctx == null ? Map.of() : ctx.resourcePendingReadBySourceId(),
                ctx == null ? Set.of() : ctx.watchedEventSourceIds(),
                ctx == null ? Map.of() : ctx.checkoutPendingReasonsBySourceId());
    }

    private Map<String, Integer> resourcePendingReadBySourceId(
            Collection<ActivityEvent> records,
            String viewerUserId) {
        String normalizedViewerUserId = normalizeId(viewerUserId);
        Set<String> sourceIds = (records == null ? List.<ActivityEvent>of() : records).stream()
                .filter(Objects::nonNull)
                .map(ActivityEvent::getSourceId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
        if (!StringUtils.hasText(normalizedViewerUserId) || sourceIds.isEmpty()) {
            return Map.of();
        }
        Set<String> runtimeOwnerIds = new LinkedHashSet<>(sourceIds);
        for (ActivityEvent record : records == null ? List.<ActivityEvent>of() : records) {
            for (EventSlotOccurrenceDto slot : record == null || record.getUpcomingSlots() == null
                    ? List.<EventSlotOccurrenceDto>of()
                    : record.getUpcomingSlots()) {
                String slotSourceId = normalizeId(slot == null ? null : slot.id());
                if (StringUtils.hasText(slotSourceId)) {
                    runtimeOwnerIds.add(slotSourceId);
                }
            }
        }
        Map<String, Integer> result = new LinkedHashMap<>();
        for (ActivitySubEventStageRuntime runtime : activitySubEventStageRuntimeRepository
                .findByOwnerIdInAndStatusNot(runtimeOwnerIds, RUNTIME_STATUS_DELETED)) {
            String parentSourceId = runtimeParentEventId(runtime == null ? null : runtime.getOwnerId());
            if (!sourceIds.contains(parentSourceId)) {
                continue;
            }
            int readPending = activitySubEventStageRuntimeMapper.resourcePendingRead(
                    runtime,
                    normalizedViewerUserId);
            if (readPending > 0) {
                result.merge(parentSourceId, readPending, Math::addExact);
            }
        }
        return result;
    }

    private String runtimeParentEventId(String runtimeOwnerId) {
        String normalizedOwnerId = normalizeId(runtimeOwnerId);
        if (normalizedOwnerId == null) return null;
        int slotMarker = normalizedOwnerId.indexOf(":slot:");
        return slotMarker > 0 ? normalizedOwnerId.substring(0, slotMarker) : normalizedOwnerId;
    }

    private Map<String, ActivitiesMembersService.OwnerMembersSnapshot> singleRecordSnapshot(ActivityEvent record) {
        String sourceId = normalizeId(record == null ? null : record.getSourceId());
        if (!StringUtils.hasText(sourceId)) {
            return Map.of();
        }
        ActivitiesMembersService.OwnerMembersSnapshot snapshot = resolveSnapshot(sourceId);
        return snapshot == null ? Map.of() : Map.of(sourceId, snapshot);
    }

    private int compareActivitiesProjection(
            EventProjection left,
            EventProjection right,
            String sort,
            String view,
            String secondaryFilter) {
        if ("distance".equals(view) || "distance".equals(sort)) {
            if ("relevant".equals(secondaryFilter)) {
                int delta = Integer.compare(left.distanceMeters(), right.distanceMeters());
                if (delta != 0) {
                    return delta;
                }
                delta = Double.compare(right.boostValue(), left.boostValue());
                if (delta != 0) {
                    return delta;
                }
                delta = Long.compare(right.startAtMs(), left.startAtMs());
                if (delta != 0) {
                    return delta;
                }
                return projectionId(left).compareTo(projectionId(right));
            }
            int delta = Integer.compare(left.distanceMeters(), right.distanceMeters());
            if (delta != 0) {
                return delta;
            }
            delta = Long.compare(right.startAtMs(), left.startAtMs());
            if (delta != 0) {
                return delta;
            }
            return projectionId(left).compareTo(projectionId(right));
        }

        if ("relevant".equals(secondaryFilter)) {
            int delta = Long.compare(left.dayMs(), right.dayMs());
            if (delta != 0) {
                return delta;
            }
            delta = Double.compare(right.boostValue(), left.boostValue());
            if (delta != 0) {
                return delta;
            }
            delta = Long.compare(right.startAtMs(), left.startAtMs());
            if (delta != 0) {
                return delta;
            }
            return projectionId(left).compareTo(projectionId(right));
        }

        if ("past".equals(secondaryFilter)) {
            int delta = Long.compare(right.dayMs(), left.dayMs());
            if (delta != 0) {
                return delta;
            }
            delta = Long.compare(right.startAtMs(), left.startAtMs());
            if (delta != 0) {
                return delta;
            }
            return projectionId(left).compareTo(projectionId(right));
        }

        int delta = Long.compare(left.dayMs(), right.dayMs());
        if (delta != 0) {
            return delta;
        }
        delta = Long.compare(left.startAtMs(), right.startAtMs());
        if (delta != 0) {
            return delta;
        }
        return projectionId(left).compareTo(projectionId(right));
    }

    private int compareExploreProjection(EventProjection left, EventProjection right, String order, String view) {
        List<Long> leftTuple = buildExploreSortTuple(left, order, view);
        List<Long> rightTuple = buildExploreSortTuple(right, order, view);
        for (int index = 0; index < leftTuple.size(); index += 1) {
            int delta = Long.compare(leftTuple.get(index), rightTuple.get(index));
            if (delta != 0) {
                return delta;
            }
        }
        return projectionId(left).compareTo(projectionId(right));
    }

    private String projectionId(EventProjection projection) {
        if (projection == null) {
            return "";
        }
        EventDto item = projection.item();
        if (item != null && StringUtils.hasText(item.id())) {
            return item.id();
        }
        return safeText(projection.record() == null ? null : projection.record().getSourceId());
    }

    private List<Long> buildExploreSortTuple(EventProjection projection, String order, String view) {
        long startAtMs = projection.startAtMs();
        long dayMs = projection.dayMs();
        long distanceMeters = projection.distanceMeters();
        long ratingValue = projection.ratingValue();
        long affinityGap = projection.affinityGap();
        long boostAffinityRank = projection.boostAffinityRank();
        long isPast = projection.past() ? 1L : 0L;
        long pastPriority = projection.past() ? 0L : 1L;

        if ("distance".equals(view)) {
            return switch (order) {
                case "past-events" -> List.of(distanceMeters, pastPriority, -startAtMs, affinityGap);
                case "nearby" -> List.of(distanceMeters, isPast, startAtMs, affinityGap);
                case "top-rated" -> List.of(distanceMeters, isPast, ratingValue, startAtMs);
                case "most-relevant" -> List.of(distanceMeters, isPast, boostAffinityRank, startAtMs);
                default -> List.of(distanceMeters, isPast, startAtMs, affinityGap);
            };
        }

        return switch (order) {
            case "past-events" -> List.of(pastPriority, -dayMs, -startAtMs, distanceMeters);
            case "nearby" -> List.of(isPast, dayMs, distanceMeters, startAtMs);
            case "top-rated" -> List.of(isPast, dayMs, ratingValue, startAtMs);
            case "most-relevant" -> List.of(isPast, dayMs, boostAffinityRank, startAtMs);
            default -> List.of(isPast, dayMs, startAtMs, distanceMeters);
        };
    }

    private List<ActivityEvent> updateItemState(EventActionRequestDto request, Consumer<ActivityEvent> updater) {
        return updateItemState(request, updater, false);
    }

    private List<ActivityEvent> updateItemState(
            EventActionRequestDto request,
            Consumer<ActivityEvent> updater,
            boolean createScopedRecord) {
        return updateItemState(request, updater, createScopedRecord, null);
    }

    private List<ActivityEvent> updateItemState(EventActionRequestDto request, Consumer<ActivityEvent> updater,
            boolean createScopedRecord, LifecyclePlan lifecycle) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        String sourceId = request == null ? null : normalizeId(request.sourceId());
        if (viewer == null || !StringUtils.hasText(sourceId)) {
            return List.of();
        }

        List<ActivityEvent> documents = resolveActionDocuments(viewer.userId(), sourceId, createScopedRecord);
        if (documents.isEmpty()) {
            return List.of();
        }

        ActivityEvent primary = lifecycle == null ? null : findPreferredEventRecord(sourceId);
        List<ActivityEvent> updated = new ArrayList<>();
        for (ActivityEvent document : documents) {
            ActivityEvent next = cloneDocument(document);
            updater.accept(next);
            next.setUpdatedDate(Instant.now().toString());
            next.setUpdatedUser(viewer.userId());
            next.setAdmins(resolveAdminUserIds(next.getSourceId(), next.getCreatorUserId()));
            next.normalizeLifecycleState();
            if (primary != null && Objects.equals(primary.getId(), next.getId()))
                lifecycleWork.prepare(next, viewer.userId(), lifecycle.available(), lifecycle.attachmentReason(),
                        lifecycle.notificationReason(), lifecycle.audience());
            updated.add(next);
        }
        List<ActivityEvent> saved = activityEventsRepository.saveAll(updated);
        if (lifecycle == null) affinityRecomputeTaskService.enqueueEventChanged(sourceId, viewer.userId());
        return saved;
    }

    private boolean isOrganizerLifecycleRequest(EventActionRequestDto request) {
        ViewerContext viewer = resolveViewer(request == null ? null : request.userId());
        String sourceId = request == null ? null : normalizeId(request.sourceId());
        if (viewer == null || !StringUtils.hasText(sourceId)) {
            return false;
        }
        ActivityEvent preferred = findPreferredEventRecord(sourceId);
        return preferred != null && isViewerAdmin(preferred, viewer.userId());
    }

    private void syncStageReminderTasksForSavedEvents(List<ActivityEvent> documents, String actorUserId) {
        if (documents == null || documents.isEmpty()) {
            return;
        }
        Map<String, ActivityEvent> preferredBySourceId = new LinkedHashMap<>();
        for (ActivityEvent document : documents) {
            if (document == null) {
                continue;
            }
            String sourceId = normalizeId(document.getSourceId());
            if (!StringUtils.hasText(sourceId) || Boolean.TRUE.equals(document.getGenerated())) {
                continue;
            }
            ActivityEvent current = preferredBySourceId.get(sourceId);
            if (current == null || shouldPreferRecord(document, current)) {
                preferredBySourceId.put(sourceId, document);
            }
        }
        for (ActivityEvent event : preferredBySourceId.values()) {
            String sourceId = normalizeId(event.getSourceId());
            if (!StringUtils.hasText(sourceId)) {
                continue;
            }
            if (Boolean.FALSE.equals(event.getPublished()) || Boolean.TRUE.equals(event.getIsTrashed())
                    || StringUtils.hasText(event.getCancelledAtIso())) {
                scheduledMessageTaskService.suspendEventStageReminders(sourceId, actorUserId);
            } else {
                scheduledMessageTaskService.scheduleEventStageReminders(event, actorUserId);
            }
        }
    }

    private List<ActivityEvent> resolveActionDocuments(String ownerUserId, String sourceId) {
        return resolveActionDocuments(ownerUserId, sourceId, false);
    }

    private List<ActivityEvent> resolveActionDocuments(String ownerUserId, String sourceId, boolean createScopedRecord) {
        ActivityEvent preferred = findPreferredEventRecord(sourceId);
        if (preferred != null && isViewerAdmin(preferred, ownerUserId)) {
            return activityEventsRepository.findBySourceId(sourceId).stream()
                    .filter(Objects::nonNull)
                    .map(this::cloneDocument)
                    .peek(ActivityEvent::normalizeLifecycleState)
                    .toList();
        }
        return activityEventsRepository.findByOwnerUserIdAndSourceId(ownerUserId, sourceId)
                .map(this::cloneDocument)
                .map(record -> {
                    record.normalizeLifecycleState();
                    return record;
                })
                .map(List::of)
                .orElseGet(() -> createScopedRecord
                        ? createScopedActionRecord(ownerUserId, sourceId, preferred)
                        : List.of());
    }

    private List<ActivityEvent> createScopedActionRecord(String ownerUserId, String sourceId, ActivityEvent preferred) {
        if (preferred == null
                || !StringUtils.hasText(ownerUserId)
                || !StringUtils.hasText(sourceId)
                || !hasTrackedUserParticipation(preferred, ownerUserId)) {
            return List.of();
        }
        ActivityEvent scoped = cloneDocument(preferred);
        scoped.setId(resolveExistingId(ownerUserId, sourceId, null));
        scoped.setVersion(null);
        scoped.setLifecycleWork(List.of());
        scoped.setSyncKey(resolveExistingSyncKey(ownerUserId, sourceId, null));
        scoped.setOwnerUserId(ownerUserId);
        scoped.setAdmins(resolveAdminUserIds(scoped.getSourceId(), scoped.getCreatorUserId()));
        scoped.normalizeLifecycleState();
        return List.of(scoped);
    }

    private List<ActivityEvent> ensurePublishedEventDocuments(List<ActivityEvent> documents, String actorUserId) {
        List<ActivityEvent> normalizedDocuments = documents == null
                ? List.of()
                : documents.stream().filter(Objects::nonNull).toList();
        LinkedHashSet<String> sourceIds = normalizedDocuments.stream()
                .map(ActivityEvent::getSourceId)
                .map(ActivityEventMapper::normalizeId)
                .filter(StringUtils::hasText)
                .collect(LinkedHashSet::new, Set::add, Set::addAll);
        for (String sourceId : sourceIds) {
            activitiesMembersService.ensureEventCreatorAdminMembership(sourceId, actorUserId);
        }
        if (sourceIds.isEmpty()) {
            return normalizedDocuments;
        }
        List<ActivityEvent> refreshed = activityEventsRepository.findBySourceIdIn(sourceIds).stream()
                .filter(Objects::nonNull)
                .toList();
        return refreshed.isEmpty() ? normalizedDocuments : refreshed;
    }

    private boolean materializePublishedMainEventChats(
            List<ActivityEvent> documents,
            String actorUserId) {
        if (chatService == null || documents == null || documents.isEmpty()) {
            return false;
        }
        Map<String, ActivityEvent> preferredBySourceId = new LinkedHashMap<>();
        for (ActivityEvent document : documents) {
            if (document == null || Boolean.TRUE.equals(document.getGenerated())) {
                continue;
            }
            String sourceId = normalizeId(document.getSourceId());
            if (!StringUtils.hasText(sourceId)) {
                continue;
            }
            ActivityEvent current = preferredBySourceId.get(sourceId);
            if (current == null || shouldPreferRecord(document, current)) {
                preferredBySourceId.put(sourceId, document);
            }
        }
        if (preferredBySourceId.isEmpty()) {
            return false;
        }

        boolean actorChatAdded = false;
        String normalizedActorUserId = normalizeId(actorUserId);
        Map<String, ActivitiesMembersService.OwnerMembersSnapshot> snapshots =
                activitiesMembersService.buildBatchOwnerSnapshots(OWNER_TYPE_EVENT, preferredBySourceId.keySet());
        for (Map.Entry<String, ActivityEvent> entry : preferredBySourceId.entrySet()) {
            ActivitiesMembersService.OwnerMembersSnapshot snapshot = snapshots.get(entry.getKey());
            List<String> acceptedUserIds = snapshot == null
                    ? List.of()
                    : normalizeIds(snapshot.acceptedMemberUserIds());
            if (acceptedUserIds.isEmpty()) {
                throw new IllegalStateException(
                        "Published event " + entry.getKey() + " has no accepted member for its main chat.");
            }
            EventConversations.PublishedMainEventChatResult result =
                    chatService.ensurePublishedMainEventChat(entry.getValue(), acceptedUserIds);
            if (result != null
                    && result.createdOwnerUserIds().contains(normalizedActorUserId)) {
                actorChatAdded = true;
            }
        }
        return actorChatAdded;
    }

    private ActivityEvent buildSyncedRecord(
            EventDetailDto request,
            DiscoveryProfile creator,
            String actorUserId,
            String sourceId,
            ActivityEvent existing,
            ActivitiesMembersService.OwnerMembersSnapshot syncedMembersSnapshot) {
        String ownerUserId = normalizeId(request.creatorUserId());
        if (!StringUtils.hasText(ownerUserId)) {
            ownerUserId = actorUserId;
        }

        ActivityEvent document = existing == null ? new ActivityEvent() : cloneDocument(existing);
        document.setWorkspaceGroupId(creator.getWorkspaceGroupId());
        ActivityEvent publishedExisting = isPublishedEventManageUpdate(existing) ? existing : null;
        boolean publishedManageMode = publishedExisting != null;
        String nowIso = Instant.now().toString();
        String parentEventId = publishedExisting != null ? safeText(publishedExisting.getParentEventId()) : safeText(request.parentEventId());
        if (!StringUtils.hasText(parentEventId) && existing != null) {
            parentEventId = safeText(existing.getParentEventId());
        }
        String slotTemplateId = publishedExisting != null ? safeText(publishedExisting.getSlotTemplateId()) : safeText(request.slotTemplateId());
        if (!StringUtils.hasText(slotTemplateId) && existing != null) {
            slotTemplateId = safeText(existing.getSlotTemplateId());
        }
        boolean generated = publishedExisting != null
                ? Boolean.TRUE.equals(publishedExisting.getGenerated())
                : request.generated() != null
                ? Boolean.TRUE.equals(request.generated())
                : existing != null && Boolean.TRUE.equals(existing.getGenerated());
        String requestedEventType = publishedExisting != null ? safeText(publishedExisting.getEventType()) : safeText(request.eventType());
        if (!StringUtils.hasText(requestedEventType) && existing != null) {
            requestedEventType = safeText(existing.getEventType());
        }
        boolean slotEvent = generated
                || "slot".equalsIgnoreCase(requestedEventType)
                || StringUtils.hasText(parentEventId);
        List<String> acceptedMemberUserIds = syncedMembersSnapshot == null
                ? persistedAcceptedMemberUserIds(existing)
                : new ArrayList<>(syncedMembersSnapshot.acceptedMemberUserIds());
        int acceptedMembers = syncedMembersSnapshot == null
                ? Math.max(normalizeCount(request.acceptedMembers()), acceptedMemberUserIds.size())
                : syncedMembersSnapshot.acceptedMembers();
        int pendingMembers = syncedMembersSnapshot == null
                ? normalizeCount(request.pendingMembers())
                : syncedMembersSnapshot.pendingMembers();
        List<String> pendingMemberUserIds = syncedMembersSnapshot == null
                ? normalizeIds(existing == null ? null : existing.getPendingMemberUserIds())
                : new ArrayList<>(syncedMembersSnapshot.pendingMemberUserIds());
        List<String> invitedMemberUserIds = syncedMembersSnapshot == null
                ? normalizeIds(existing == null ? null : existing.getInvitedMemberUserIds())
                : new ArrayList<>(syncedMembersSnapshot.invitedMemberUserIds());
        List<String> pendingRequestMemberUserIds = syncedMembersSnapshot == null
                ? normalizeIds(existing == null ? null : existing.getPendingRequestMemberUserIds())
                : new ArrayList<>(syncedMembersSnapshot.pendingRequestMemberUserIds());

        if (publishedManageMode) {
            Integer effectiveCapacityMax = resolvePublishedCapacityMax(
                    existing,
                    nullableCount(request.capacityMax()),
                    acceptedMembers);
            document.setCapacityMax(effectiveCapacityMax);
            document.setCapacityTotal(resolvePublishedCapacityTotal(effectiveCapacityMax, acceptedMembers));
            document.setTicketing(existing != null
                    && (Boolean.TRUE.equals(existing.getTicketing()) || Boolean.TRUE.equals(request.ticketing())));
            document.setAcceptedMembers(acceptedMembers);
            document.setPendingMembers(pendingMembers);
            document.setAcceptedMemberUserIds(acceptedMemberUserIds);
            document.setPendingMemberUserIds(pendingMemberUserIds);
            document.setInvitedMemberUserIds(invitedMemberUserIds);
            document.setPendingRequestMemberUserIds(pendingRequestMemberUserIds);
            document.setAdmins(syncedMembersSnapshot == null
                    ? normalizeIds(existing == null ? null : existing.getAdmins())
                    : new ArrayList<>(syncedMembersSnapshot.adminUserIds()));
            if ("Mingle".equals(normalizeEventMode(existing == null ? null : existing.getMode()))) {
                document.setMingleConfiguration(mergePublishedMingleConfiguration(
                        sourceId,
                        existing == null ? null : existing.getMingleConfiguration(),
                        request.mingleConfiguration()));
            }
            document.setFull(directRecordFull(document));
            document.setUpdatedDate(nowIso);
            document.setUpdatedUser(actorUserId);
            document.normalizeLifecycleState();
            return document;
        }

        // Only new canonical documents compete for this _id. Owner copies keep their own IDs.
        if (existing == null) document.setId("event:" + sourceId);
        String syncKey = normalizeId(existing == null ? request.syncKey() : existing.getSyncKey());
        document.setSyncKey(StringUtils.hasText(syncKey) ? syncKey : UUID.randomUUID().toString());
        document.setSourceId(sourceId);
        document.setOwnerUserId(ownerUserId);
        document.setAvatar(resolveCreatorInitials(request.creatorInitials(), creator, request.creatorName()));
        document.setTitle(safeText(request.title()));
        document.setSubtitle(safeText(request.subtitle()));
        document.setTimeframe(safeText(request.timeframe()));
        document.setInviter(existing == null ? null : existing.getInviter());
        document.setUnread(existing == null ? 0 : normalizeCount(existing.getUnread()));
        document.setActivity(normalizeCount(request.activity()));
        String requestedStatus = normalizeEventStatus(request.status());
        document.setStatus(ActivityEvent.STATUS_DRAFT.equals(requestedStatus) ? ActivityEvent.STATUS_DRAFT : ActivityEvent.STATUS_ACTIVE);
        document.setTrashedAtIso(existing == null ? null : existing.getTrashedAtIso());
        document.setCreatorUserId(ownerUserId);
        document.setCreatorName(resolveCreatorName(request.creatorName(), creator));
        document.setCreatorInitials(resolveCreatorInitials(request.creatorInitials(), creator, request.creatorName()));
        document.setCreatorGender(resolveCreatorGender(request.creatorGender(), creator));
        document.setCreatorCity(resolveCreatorCity(request.creatorCity(), creator));
        document.setVisibility(publishedExisting != null ? safeText(publishedExisting.getVisibility()) : resolveVisibility(request.visibility(), existing));
        document.setBlindMode(publishedExisting != null ? safeText(publishedExisting.getBlindMode()) : resolveBlindMode(request.blindMode(), existing));
        String normalizedFrequency = publishedManageMode
                ? normalizeEventFrequency(existing == null ? null : existing.getFrequency())
                : normalizeEventFrequency(StringUtils.hasText(request.frequency()) ? request.frequency().trim() : safeText(existing == null ? null : existing.getFrequency()));
        document.setFrequency(normalizedFrequency);
        document.setStartAtIso(publishedManageMode
                ? normalizeDateTime(existing == null ? null : existing.getStartAtIso(), nowIso)
                : normalizeDateTime(request.startAtIso(), existing == null ? nowIso : existing.getStartAtIso()));
        document.setEndAtIso(publishedManageMode
                ? normalizeDateTime(existing == null ? null : existing.getEndAtIso(), document.getStartAtIso())
                : normalizeDateTime(request.endAtIso(), document.getStartAtIso()));
        resetExpiredOnBoundaryChange(document, existing);
        document.setDistanceKm(null);
        List<String> gallery = resolveEventImages(request, existing, publishedManageMode);
        document.setImageUrls(gallery);
        document.setImageDetails(normalizeImageDetails(
                publishedManageMode || request.imageDetails() == null
                        ? (existing == null ? null : existing.getImageDetails()) : request.imageDetails(), gallery));
        document.setImageUrl(gallery.isEmpty() ? "" : gallery.get(0));
        document.setSourceLink(request.sourceLink() == null
                ? safeText(existing == null ? null : existing.getSourceLink()) : request.sourceLink().trim());
        document.setLocation(StringUtils.hasText(request.location()) ? request.location().trim() : safeText(existing == null ? null : existing.getLocation()));
        document.setLocationCoordinates(request.locationCoordinates() != null
                ? cloneLocation(request.locationCoordinates())
                : (existing != null && existing.getLocationCoordinates() != null
                        ? cloneLocation(existing.getLocationCoordinates())
                        : toLocationCoordinatesDto(creator == null ? null : creator.getLocationCoordinates())));
        document.setLocationGeo(toGeoPoint(document.getLocationCoordinates()));
        Integer requestedCapacityMax = nullableCount(request.capacityMax());
        Integer effectiveCapacityMax = publishedManageMode
                ? resolvePublishedCapacityMax(existing, requestedCapacityMax, acceptedMembers)
                : requestedCapacityMax;
        document.setCapacityMin(publishedManageMode
                ? nullableCount(existing == null ? null : existing.getCapacityMin())
                : nullableCount(request.capacityMin()));
        document.setCapacityMax(effectiveCapacityMax);
        document.setCapacityTotal(publishedManageMode
                ? resolvePublishedCapacityTotal(effectiveCapacityMax, acceptedMembers)
                : resolveCapacityTotal(request, existing, acceptedMembers, syncedMembersSnapshot));
        document.setAutoInviter(request.autoInviter() != null ? request.autoInviter() : existing != null && Boolean.TRUE.equals(existing.getAutoInviter()));
        if (StringUtils.hasText(creator.getWorkspaceGroupId())) {
            var group = groupDirectory.findById(creator.getWorkspaceGroupId()).orElse(null);
            if (group != null && !group.priorityEnabled()) document.setAutoInviter(false);
        }
        document.setTicketing(publishedManageMode
                ? existing != null && (Boolean.TRUE.equals(existing.getTicketing()) || Boolean.TRUE.equals(request.ticketing()))
                : request.ticketing() != null ? request.ticketing() : existing != null && Boolean.TRUE.equals(existing.getTicketing()));
        document.setApprovalRequired(publishedManageMode
                ? existing != null && Boolean.TRUE.equals(existing.getApprovalRequired())
                : request.approvalRequired() != null ? request.approvalRequired() : existing != null && Boolean.TRUE.equals(existing.getApprovalRequired()));
        Integer paymentDeadlineHours = request.paymentDeadlineHours() != null
                ? request.paymentDeadlineHours() : existing == null ? Integer.valueOf(4) : existing.getPaymentDeadlineHours();
        if (paymentDeadlineHours != null && paymentDeadlineHours < 0) {
            throw new ResponseStatusException(HttpStatus.BAD_REQUEST, "Payment deadline hours must not be negative.");
        }
        document.setPaymentDeadlineHours(paymentDeadlineHours == null ? 4 : paymentDeadlineHours);
        document.setPaymentDeadlineEnabled(request.paymentDeadlineEnabled() != null
                ? request.paymentDeadlineEnabled() : existing == null || !Boolean.FALSE.equals(existing.getPaymentDeadlineEnabled()));
        document.setPricing(publishedManageMode
                ? existing == null ? null : clonePricing(existing.getPricing())
                : request.pricing() != null ? clonePricing(request.pricing()) : existing == null ? null : clonePricing(existing.getPricing()));
        document.setPoliciesEnabled(publishedManageMode
                ? existing != null && Boolean.TRUE.equals(existing.getPoliciesEnabled())
                : Boolean.TRUE.equals(request.policiesEnabled()));
        document.setPolicies(publishedManageMode
                ? clonePolicies(existing == null ? null : existing.getPolicies())
                : clonePolicies(request.policies()));
        List<EventSlotTemplateDto> nextSlotTemplates = publishedManageMode
                ? cloneSlotTemplates(existing == null ? null : existing.getSlotTemplates())
                : cloneSlotTemplates(request.slotTemplates());
        boolean slotsRequested = publishedManageMode
                ? existing != null && Boolean.TRUE.equals(existing.getSlotsEnabled())
                : !slotEvent && Boolean.TRUE.equals(request.slotsEnabled());
        boolean slotsEnabled = slotsRequested && !nextSlotTemplates.isEmpty();
        document.setSlotsEnabled(slotsEnabled);
        document.setSlotTemplates(slotEvent || !slotsEnabled ? List.of() : nextSlotTemplates);
        if (!slotsEnabled) {
            document.setFrequency("One-time");
        }
        document.setParentEventId(slotEvent ? parentEventId : null);
        document.setSlotTemplateId(slotEvent ? slotTemplateId : null);
        document.setGenerated(slotEvent && generated);
        document.setEventType(slotEvent ? "slot" : "main");
        document.setUpcomingSlots(slotEvent ? List.of() : cloneSlotOccurrences(existing == null ? null : existing.getUpcomingSlots()));
        document.setAcceptedMembers(acceptedMembers);
        document.setPendingMembers(pendingMembers);
        document.setAcceptedMemberUserIds(acceptedMemberUserIds);
        document.setPendingMemberUserIds(pendingMemberUserIds);
        document.setInvitedMemberUserIds(invitedMemberUserIds);
        document.setPendingRequestMemberUserIds(pendingRequestMemberUserIds);
        document.setFull(directRecordFull(document));
        String campaignId = normalizeId(request.campaignId());
        if (StringUtils.hasText(campaignId) && !campaignId.equals(existing == null ? null : existing.getCampaignId())) {
            var campaignActor = campaigns.actor(request.userId());
            var campaign = campaigns.visible(campaignActor, campaignId);
            if (!campaign.ownerUserId().equals(campaignActor.getUserId()) || !"published".equals(campaign.status()))
                throw new org.springframework.web.server.ResponseStatusException(org.springframework.http.HttpStatus.FORBIDDEN);
        }
        document.setCampaignId(StringUtils.hasText(campaignId) ? campaignId : null);
        document.setTopics(normalizeStrings(request.topics()));
        String nextMode = normalizeEventMode(publishedManageMode
                ? safeText(existing == null ? null : existing.getMode())
                : safeText(request.mode()));
        MingleConfigurationDto nextMingleConfiguration = "Mingle".equals(nextMode)
                ? publishedManageMode
                        ? mergePublishedMingleConfiguration(
                                sourceId,
                                existing == null ? null : existing.getMingleConfiguration(),
                                request.mingleConfiguration())
                        : normalizeMingleConfiguration(request.mingleConfiguration())
                : null;
        List<SubEventDefinitionDto> nextSubEventDefinitions = publishedManageMode
                ? cloneSubEventDefinitions(existing == null ? null : existing.getSubEventDefinitions())
                : cloneSubEventDefinitions(request.subEventDefinitions());
        boolean subEventsRequested = publishedManageMode
                ? existing == null || existing.getSubEventsEnabled() == null || Boolean.TRUE.equals(existing.getSubEventsEnabled())
                : request.subEventsEnabled() == null || Boolean.TRUE.equals(request.subEventsEnabled());
        boolean subEventsEnabled = subEventsRequested
                && ("Mingle".equals(nextMode) || !nextSubEventDefinitions.isEmpty());
        document.setSubEventsEnabled(subEventsEnabled);
        document.setSubEventDefinitions(nextSubEventDefinitions);
        document.setSubEvents(List.of());
        document.setMode(nextMode);
        document.setMingleConfiguration(nextMingleConfiguration);
        document.setRating(existing == null ? 0d : safeDouble(existing.getRating()));
        var scores = absoluteAffinityService.calculate(document, affinityParticipantIds(creator, acceptedMemberUserIds));
        document.setAffinity(scores.affinity());
        document.setBoost(scores.boost());
        document.setCreatedDate(existing == null ? nowIso : safeText(existing.getCreatedDate()));
        document.setCreatedUser(existing == null ? actorUserId : safeText(existing.getCreatedUser()));
        document.setUpdatedDate(nowIso);
        document.setUpdatedUser(actorUserId);
        document.setAdmins(syncedMembersSnapshot == null
                ? normalizeIds(existing == null ? null : existing.getAdmins())
                : new ArrayList<>(syncedMembersSnapshot.adminUserIds()));
        document.normalizeLifecycleState();
        return document;
    }

    private void resetExpiredOnBoundaryChange(ActivityEvent document, ActivityEvent existing) {
        if (document == null) {
            return;
        }
        if (existing == null) {
            document.setIsExpired(false);
            return;
        }
        String previousBoundary = expiryBoundaryIso(existing);
        String nextBoundary = expiryBoundaryIso(document);
        if (!Objects.equals(previousBoundary, nextBoundary)) {
            document.setIsExpired(false);
        }
    }

    private String expiryBoundaryIso(ActivityEvent event) {
        if (event == null) {
            return "";
        }
        return firstNonBlank(event.getEndAtIso(), event.getStartAtIso());
    }

    private List<String> affinityParticipantIds(DiscoveryProfile creator, List<String> acceptedMemberUserIds) {
        LinkedHashSet<String> ids = new LinkedHashSet<>();
        String creatorUserId = normalizeId(creator == null ? null : creator.getUserId());
        if (StringUtils.hasText(creatorUserId)) ids.add(creatorUserId);
        ids.addAll(normalizeIds(acceptedMemberUserIds));
        return List.copyOf(ids);
    }

    private List<String> persistedAcceptedMemberUserIds(ActivityEvent existing) {
        return normalizeIds(existing == null ? null : existing.getAcceptedMemberUserIds());
    }

    private int resolveCapacityTotal(
            EventDetailDto request,
            ActivityEvent existing,
            int acceptedMembers,
            ActivitiesMembersService.OwnerMembersSnapshot syncedMembersSnapshot) {
        int requestedCapacity = Math.max(normalizeCount(request.capacityTotal()), Math.max(nullableCount(request.capacityMax()) == null ? 0 : nullableCount(request.capacityMax()), acceptedMembers));
        if (requestedCapacity > 0) {
            return requestedCapacity;
        }
        if (syncedMembersSnapshot != null && syncedMembersSnapshot.capacityTotal() != null) {
            return Math.max(acceptedMembers, syncedMembersSnapshot.capacityTotal());
        }
        return Math.max(acceptedMembers, existing == null ? 0 : normalizeCount(existing.getCapacityTotal()));
    }

    private boolean isPublishedEventManageUpdate(ActivityEvent existing) {
        return existing != null
                && !Boolean.FALSE.equals(existing.getPublished())
                && !ActivityEvent.STATUS_DRAFT.equals(safeText(existing.getStatus()));
    }

    private boolean isPublishedEventManageNoOp(ActivityEvent existing, ActivityEvent next) {
        return isPublishedEventManageUpdate(existing)
                && next != null
                && normalizeCount(existing.getCapacityMax()) == normalizeCount(next.getCapacityMax())
                && Boolean.TRUE.equals(existing.getTicketing()) == Boolean.TRUE.equals(next.getTicketing())
                && Objects.equals(existing.getMingleConfiguration(), next.getMingleConfiguration());
    }

    private Integer resolvePublishedCapacityMax(ActivityEvent existing, Integer requestedCapacityMax, int acceptedMembers) {
        int existingMax = normalizeCount(existing == null ? null : existing.getCapacityMax());
        int requestedMax = requestedCapacityMax == null ? existingMax : Math.max(0, requestedCapacityMax);
        int nextMax = Math.max(requestedMax, Math.max(0, acceptedMembers));
        return nextMax > 0 ? nextMax : null;
    }

    private int resolvePublishedCapacityTotal(Integer capacityMax, int acceptedMembers) {
        return Math.max(Math.max(capacityMax == null ? 0 : capacityMax, acceptedMembers), 0);
    }

    private String resolveExistingId(String ownerUserId, String sourceId, ActivityEvent existing) {
        if (existing != null && StringUtils.hasText(existing.getId())) {
            return existing.getId();
        }
        return activityEventsRepository.findByOwnerUserIdAndSourceId(ownerUserId, sourceId)
                .map(ActivityEvent::getId)
                .filter(StringUtils::hasText)
                .orElseGet(() -> new ObjectId().toHexString());
    }

    private String resolveExistingSyncKey(String ownerUserId, String sourceId, String preferred) {
        if (StringUtils.hasText(preferred)) {
            return preferred.trim();
        }
        return activityEventsRepository.findByOwnerUserIdAndSourceId(ownerUserId, sourceId)
                .map(ActivityEvent::getSyncKey)
                .filter(StringUtils::hasText)
                .orElseGet(() -> UUID.randomUUID().toString());
    }

    private List<ActivityEvent> allEventDocuments() {
        EventQueryContext ctx = ACTIVE_CONTEXT.get();
        if (ctx != null) {
            return ctx.allEvents();
        }
        return activityEventsRepository.findAll().stream()
                .filter(Objects::nonNull)
                .filter(record -> StringUtils.hasText(normalizeId(record.getSourceId())))
                .toList();
    }

    private List<ActivityEvent> allEventDocuments(ViewerContext viewer) {
        EventQueryContext ctx = ACTIVE_CONTEXT.get();
        if (ctx != null) {
            return ctx.mergedEvents();
        }
        if (viewer == null || viewer.locationCoordinates() == null) {
            return allEventDocuments();
        }

        List<ActivityEvent> fallback = allEventDocuments();
        List<ActivityEvent> geoOrdered = geoOrderedEventDocuments(viewer.locationCoordinates());
        if (geoOrdered.isEmpty()) {
            return fallback;
        }

        LinkedHashMap<String, ActivityEvent> merged = new LinkedHashMap<>();
        for (ActivityEvent record : geoOrdered) {
            String documentId = normalizeId(record == null ? null : record.getId());
            if (StringUtils.hasText(documentId)) {
                merged.put(documentId, record);
            }
        }
        for (ActivityEvent record : fallback) {
            String documentId = normalizeId(record == null ? null : record.getId());
            if (StringUtils.hasText(documentId) && !merged.containsKey(documentId)) {
                merged.put(documentId, record);
            }
        }
        return new ArrayList<>(merged.values());
    }

    private List<ActivityEvent> geoOrderedEventDocuments(LocationCoordinatesDto viewerCoordinates) {
        GeoJsonPoint viewerPoint = toGeoPoint(viewerCoordinates);
        if (viewerPoint == null) {
            return List.of();
        }

        Document geoNearStage = new Document("$geoNear", new Document("near", toGeoJsonDocument(viewerPoint))
                .append("distanceField", "distanceSortValue")
                .append("spherical", true)
                .append("key", "locationGeo")
                .append("query", new Document("status", ActivityEvent.STATUS_ACTIVE)
                        .append("generated", new Document("$ne", true))));

        List<Document> rawDocuments;
        try {
            rawDocuments = mongoTemplate.getCollection(mongoTemplate.getCollectionName(ActivityEvent.class))
                    .aggregate(List.of(geoNearStage))
                    .into(new ArrayList<>());
        } catch (RuntimeException exception) {
            if (isMissingGeoNearIndex(exception)) {
                logMissingEventGeoIndexWarning();
                return List.of();
            }
            throw exception;
        }

        List<ActivityEvent> ordered = new ArrayList<>();
        for (Document rawDocument : rawDocuments) {
            ActivityEvent record = readGeoOrderedDocument(rawDocument);
            if (record != null && isCanonicalExploreRecord(record)) {
                ordered.add(record);
            }
        }
        return ordered;
    }

    private boolean isMissingGeoNearIndex(Throwable throwable) {
        Throwable current = throwable;
        while (current != null) {
            if (current instanceof com.mongodb.MongoCommandException commandException
                    && commandException.getErrorCode() == MONGO_NO_QUERY_EXECUTION_PLANS_CODE
                    && safeText(commandException.getErrorMessage()).contains("$geoNear")) {
                return true;
            }
            current = current.getCause();
        }
        return false;
    }

    private void logMissingEventGeoIndexWarning() {
        if (MISSING_EVENT_GEO_INDEX_WARNING_LOGGED.compareAndSet(false, true)) {
            LOGGER.warn("Missing 2dsphere index for events.locationGeo. Falling back to non-geo event ordering.");
        }
    }

    private boolean hasTrackedUserParticipation(ActivityEvent record, String userId) {
        if (record == null || !StringUtils.hasText(userId)) {
            return false;
        }
        EventQueryContext ctx = ACTIVE_CONTEXT.get();
        String sourceId = normalizeId(record.getSourceId());
        if (ctx != null && StringUtils.hasText(sourceId)) {
            if (ctx.trackedEventSourceIds().contains(sourceId)) {
                return true;
            }
            String status = safeText(ctx.trackedEventStatusesBySourceId().get(sourceId));
            return MEMBER_STATUS_ACCEPTED.equals(status)
                    || MEMBER_STATUS_PENDING.equals(status)
                    || MEMBER_STATUS_INVITED.equals(status)
                    || MEMBER_STATUS_DELETED.equals(status);
        }
        return resolveAcceptedMemberUserIds(record).contains(userId)
                || resolvePendingRequestMemberUserIds(record).contains(userId)
                || resolveInvitedMemberUserIds(record).contains(userId);
    }

    private boolean hasAcceptedParticipation(ActivityEvent record, String userId) {
        if (record == null || !StringUtils.hasText(userId) || isViewerAdmin(record, userId)) {
            return false;
        }
        String trackedStatus = trackedEventMembershipStatus(record);
        if (MEMBER_STATUS_ACCEPTED.equals(trackedStatus)) {
            return !hasPendingPaymentParticipation(record, userId);
        }
        if (MEMBER_STATUS_PENDING.equals(trackedStatus)) {
            return false;
        }
        if (!resolveAcceptedMemberUserIds(record).contains(userId)) {
            return false;
        }
        return !hasPendingPaymentParticipation(record, userId);
    }

    private boolean isPendingParticipation(ActivityEvent record, String userId) {
        if (record == null || !StringUtils.hasText(userId) || isViewerAdmin(record, userId)) {
            return false;
        }
        String trackedStatus = trackedEventMembershipStatus(record);
        if (MEMBER_STATUS_ACCEPTED.equals(trackedStatus)) {
            return hasPendingPaymentParticipation(record, userId);
        }
        if (MEMBER_STATUS_PENDING.equals(trackedStatus)) {
            return !hasInvitationMembership(record, userId);
        }
        if (resolveAcceptedMemberUserIds(record).contains(userId)) {
            return hasPendingPaymentParticipation(record, userId);
        }
        return resolvePendingRequestMemberUserIds(record).contains(userId);
    }

    private boolean hasInvitationMembership(ActivityEvent record, String userId) {
        if (record == null || !StringUtils.hasText(userId)) {
            return false;
        }
        if (resolveInvitedMemberUserIds(record).contains(userId)) {
            return true;
        }
        String trackedStatus = trackedEventMembershipStatus(record);
        return MEMBER_STATUS_INVITED.equals(trackedStatus);
    }

    private String trackedEventMembershipStatus(ActivityEvent record) {
        String sourceId = normalizeId(record == null ? null : record.getSourceId());
        if (!StringUtils.hasText(sourceId)) {
            return "";
        }
        EventQueryContext ctx = ACTIVE_CONTEXT.get();
        return ctx == null ? "" : safeText(ctx.trackedEventStatusesBySourceId().get(sourceId));
    }

    private boolean hasPendingPaymentParticipation(ActivityEvent record, String userId) {
        if (record == null || !StringUtils.hasText(userId) || !Boolean.TRUE.equals(record.getTicketing())) {
            return false;
        }
        String sourceId = normalizeId(record.getSourceId());
        EventQueryContext ctx = ACTIVE_CONTEXT.get();
        if (ctx != null) {
            return ctx.pendingPaymentEventSourceIds().contains(sourceId);
        }
        return paymentService.hasPendingEventJoin(userId, sourceId);
    }

    private boolean hasVisibleCheckoutBasket(ActivityEvent record) {
        String sourceId = normalizeId(record == null ? null : record.getSourceId());
        EventQueryContext ctx = ACTIVE_CONTEXT.get();
        return StringUtils.hasText(sourceId)
                && ctx != null
                && ctx.checkoutResultStatesBySourceId().containsKey(sourceId);
    }

    private boolean hasTopic(ActivityEvent record, String topic) {
        return normalizeStrings(record.getTopics()).stream()
                .map(this::normalizeTopic)
                .anyMatch(topic::equals);
    }

    private boolean exploreHasFriendGoing(ActivityEvent record, String activeUserId) {
        List<String> candidateUserIds = new ArrayList<>();
        candidateUserIds.add(normalizeId(record.getCreatorUserId()));
        candidateUserIds.addAll(resolveAcceptedMemberUserIds(record));
        return candidateUserIds.stream()
                .filter(StringUtils::hasText)
                .filter(userId -> !userId.equals(activeUserId))
                .anyMatch(userId -> isFriendOfActiveUser(userId, activeUserId));
    }

    private boolean exploreHasOpenSpots(ActivityEvent record) {
        return !isRecordFull(record);
    }

    private boolean isViewerAdmin(ActivityEvent record, String viewerUserId) {
        if (record == null || !WorkspaceContext.allows(record.getWorkspaceGroupId()) || !StringUtils.hasText(viewerUserId)) {
            return false;
        }
        if (viewerUserId.equals(normalizeId(record.getCreatorUserId()))) {
            return true;
        }
        ActivitiesMembersService.OwnerMembersSnapshot snapshot = resolveMembersSnapshot(record);
        if (snapshot != null) {
            return snapshot.hasAcceptedAdminRole(viewerUserId);
        }
        return normalizeIds(record.getAdmins()).contains(viewerUserId);
    }

    private ActivityEvent findPreferredEventRecord(String sourceId) {
        String normalizedSourceId = normalizeId(sourceId);
        if (!StringUtils.hasText(normalizedSourceId)) {
            return null;
        }
        return computePreferredEventRecords(loadEventDocumentsBySourceIds(List.of(normalizedSourceId))).stream()
                .findFirst()
                .orElse(null);
    }

    private ActivityEvent findActiveGeneratedSlotRecord(String sourceId) {
        String normalizedSourceId = normalizeId(sourceId);
        if (!StringUtils.hasText(normalizedSourceId)) {
            return null;
        }
        return loadEventDocumentsBySourceIds(List.of(normalizedSourceId)).stream()
                .filter(this::isGeneratedSlotRecord)
                .filter(record -> ActivityEvent.STATUS_ACTIVE.equals(safeText(record.getStatus())))
                .findFirst()
                .orElse(null);
    }

    private ActivityEvent findPreferredEventDetailRecord(String sourceId) {
        String normalizedSourceId = normalizeId(sourceId);
        if (!StringUtils.hasText(normalizedSourceId)) {
            return null;
        }
        ActivityEvent best = null;
        int bestScore = Integer.MIN_VALUE;
        for (ActivityEvent record : loadEventDocumentsBySourceIds(List.of(normalizedSourceId))) {
            int score = eventDetailRecordScore(record);
            if (best == null || score > bestScore) {
                best = record;
                bestScore = score;
            }
        }
        return best;
    }

    private int eventDetailRecordScore(ActivityEvent record) {
        if (record == null) {
            return Integer.MIN_VALUE;
        }
        int score = 0;
        // The creator-owned document is the canonical editor document. Participant
        // and member-scoped copies intentionally contain only list/runtime state.
        String ownerUserId = normalizeId(record.getOwnerUserId());
        String creatorUserId = normalizeId(record.getCreatorUserId());
        if (StringUtils.hasText(ownerUserId) && ownerUserId.equals(creatorUserId)) {
            score += 1_000_000;
        }
        score += record.getSubEventDefinitions() == null ? 0 : record.getSubEventDefinitions().size() * 10_000;
        score += record.getSlotTemplates() == null ? 0 : record.getSlotTemplates().size() * 1_000;
        score += record.getPolicies() == null ? 0 : record.getPolicies().size() * 100;
        score += record.getPricing() == null ? 0 : 50;
        score += StringUtils.hasText(record.getSourceLink()) ? 10 : 0;
        score += StringUtils.hasText(record.getBlindMode()) ? 5 : 0;
        return score;
    }

    private List<ActivityEvent> loadEventDocumentsBySourceIds(Collection<String> sourceIds) {
        List<String> normalizedSourceIds = normalizeIds(sourceIds);
        if (normalizedSourceIds.isEmpty()) {
            return List.of();
        }
        List<ActivityEvent> documents = activityEventsRepository.findBySourceIdIn(normalizedSourceIds);
        return (documents == null ? List.<ActivityEvent>of() : documents).stream()
                .filter(Objects::nonNull)
                .filter(record -> StringUtils.hasText(normalizeId(record.getSourceId())))
                .map(this::cloneDocument)
                .peek(ActivityEvent::normalizeLifecycleState)
                .toList();
    }

    private List<ActivityEvent> loadEventListCardDocumentsBySourceIds(Collection<String> sourceIds) {
        List<String> normalizedSourceIds = normalizeIds(sourceIds);
        if (normalizedSourceIds.isEmpty()) {
            return List.of();
        }
        Query query = new Query(Criteria.where("sourceId").in(normalizedSourceIds));
        query.with(Sort.by(Sort.Direction.ASC, "startAtIso", "sourceId"));
        includeEventListCardFields(query);
        query.fields().include("workspaceGroupId");
        return mongoTemplate.find(query, ActivityEvent.class).stream()
                .filter(Objects::nonNull)
                .filter(record -> StringUtils.hasText(normalizeId(record.getSourceId())))
                .map(this::cloneDocument)
                .peek(ActivityEvent::normalizeLifecycleState)
                .toList();
    }

    private void includeEventListCardFields(Query query) {
        query.fields()
                .include("sourceId")
                .include("campaignId")
                .include("ownerUserId")
                .include("status")
                .include("admins")
                .include("avatar")
                .include("title")
                .include("subtitle")
                .include("timeframe")
                .include("unread")
                .include("activity")
                .include("creatorUserId")
                .include("creatorName")
                .include("creatorInitials")
                .include("creatorCity")
                .include("organizerUserId")
                .include("visibility")
                .include("startAtIso")
                .include("endAtIso")
                .include("distanceKm")
                .include("imageUrl")
                .include("location")
                .include("locationCoordinates")
                .include("capacityMin")
                .include("capacityMax")
                .include("capacityTotal")
                .include("full")
                .include("ticketing")
                .include("approvalRequired")
                .include("paymentDeadlineHours")
                .include("paymentDeadlineEnabled")
                .include("pricing")
                .include("policiesEnabled")
                .include("policies")
                .include("parentEventId")
                .include("slotTemplateId")
                .include("generated")
                .include("eventType")
                .include("mode")
                .include("slotsEnabled")
                .include("slotTemplates")
                .include("upcomingSlots")
                .include("subEventsEnabled")
                .include("subEventDefinitions")
                .include("subEvents")
                .include("currentStage")
                .include("acceptedMembers")
                .include("pendingMembers")
                .include("acceptedMemberUserIds")
                .include("pendingMemberUserIds")
                .include("invitedMemberUserIds")
                .include("pendingRequestMemberUserIds")
                .include("topics")
                .include("rating")
                .include("boost")
                .include("affinity");
    }

    private ActivitiesMembersService.OwnerMembersSnapshot resolveMembersSnapshot(ActivityEvent record) {
        if (record == null || !StringUtils.hasText(normalizeId(record.getSourceId()))) {
            return null;
        }
        return resolveSnapshot(normalizeId(record.getSourceId()));
    }

    private ActivitiesMembersService.OwnerMembersSnapshot resolveSnapshot(String sourceId) {
        if (!StringUtils.hasText(sourceId)) {
            return null;
        }
        EventQueryContext ctx = ACTIVE_CONTEXT.get();
        if (ctx != null) {
            return ctx.snapshotsBySourceId().get(sourceId);
        }
        return activitiesMembersService.queryOwnerSnapshot(OWNER_TYPE_EVENT, sourceId);
    }

    private List<String> resolveAdminUserIds(String sourceId, String creatorUserId) {
        LinkedHashSet<String> adminUserIds = new LinkedHashSet<>();
        ActivitiesMembersService.OwnerMembersSnapshot snapshot = resolveSnapshot(normalizeId(sourceId));
        if (snapshot != null) {
            adminUserIds.addAll(snapshot.adminUserIds());
        }
        String normalizedCreatorUserId = normalizeId(creatorUserId);
        if (StringUtils.hasText(normalizedCreatorUserId)) {
            adminUserIds.add(normalizedCreatorUserId);
        }
        return new ArrayList<>(adminUserIds);
    }

    private List<String> resolveAdminUserIds(ActivityEvent record) {
        LinkedHashSet<String> adminUserIds = new LinkedHashSet<>();
        ActivitiesMembersService.OwnerMembersSnapshot snapshot =
                resolveSnapshot(normalizeId(record == null ? null : record.getSourceId()));
        if (snapshot != null) {
            adminUserIds.addAll(snapshot.adminUserIds());
        } else {
            adminUserIds.addAll(normalizeIds(record == null ? null : record.getAdmins()));
        }
        String creatorUserId = normalizeId(record == null ? null : record.getCreatorUserId());
        if (StringUtils.hasText(creatorUserId)) {
            adminUserIds.add(creatorUserId);
        }
        return new ArrayList<>(adminUserIds);
    }

    private List<String> resolveAcceptedMemberUserIds(ActivityEvent record) {
        ActivitiesMembersService.OwnerMembersSnapshot snapshot = resolveMembersSnapshot(record);
        if (snapshot != null) {
            return new ArrayList<>(snapshot.acceptedMemberUserIds());
        }
        return persistedAcceptedMemberUserIds(record);
    }

    private List<String> resolvePendingMemberUserIds(ActivityEvent record) {
        ActivitiesMembersService.OwnerMembersSnapshot snapshot = resolveMembersSnapshot(record);
        if (snapshot != null) {
            return new ArrayList<>(snapshot.pendingMemberUserIds());
        }
        return normalizeIds(record == null ? null : record.getPendingMemberUserIds());
    }

    private List<String> resolveInvitedMemberUserIds(ActivityEvent record) {
        ActivitiesMembersService.OwnerMembersSnapshot snapshot = resolveMembersSnapshot(record);
        if (snapshot != null) {
            return new ArrayList<>(snapshot.invitedMemberUserIds());
        }
        return normalizeIds(record == null ? null : record.getInvitedMemberUserIds());
    }

    private List<String> resolvePendingRequestMemberUserIds(ActivityEvent record) {
        ActivitiesMembersService.OwnerMembersSnapshot snapshot = resolveMembersSnapshot(record);
        if (snapshot != null) {
            return new ArrayList<>(snapshot.pendingRequestMemberUserIds());
        }
        return normalizeIds(record == null ? null : record.getPendingRequestMemberUserIds());
    }

    private boolean isFriendOfActiveUser(String userId, String activeUserId) {
        return friendshipFacts.areFriends(userId, activeUserId);
    }

    private int hashText(String value) {
        int hash = 0;
        for (int index = 0; index < value.length(); index += 1) {
            hash = (hash * 31 + value.charAt(index)) % 104729;
        }
        return Math.abs(hash);
    }

    private int resolveCursorStartIndex(List<EventProjection> items, String cursor) {
        String cursorId = parseCursorId(cursor);
        if (!StringUtils.hasText(cursorId)) {
            return 0;
        }
        for (int index = 0; index < items.size(); index += 1) {
            if (cursorId.equals(projectionId(items.get(index)))) {
                return index + 1;
            }
        }
        return 0;
    }

    private int resolveRecordCursorStartIndex(List<ActivityEvent> items, String cursor) {
        String cursorId = parseCursorId(cursor);
        if (!StringUtils.hasText(cursorId)) {
            return 0;
        }
        for (int index = 0; index < items.size(); index += 1) {
            if (cursorId.equals(normalizeId(items.get(index).getSourceId()))) {
                return index + 1;
            }
        }
        return 0;
    }

    private String serializeCursor(EventDto item) {
        if (item == null || !StringUtils.hasText(item.id())) {
            return null;
        }
        return serializeCursorId(item.id());
    }

    private String serializeCursorId(String id) {
        String normalizedId = normalizeId(id);
        if (!StringUtils.hasText(normalizedId)) {
            return null;
        }
        try {
            return OBJECT_MAPPER.writeValueAsString(Map.of("id", normalizedId));
        } catch (Exception ignored) {
            return normalizedId;
        }
    }

    private String parseCursorId(String cursor) {
        if (!StringUtils.hasText(cursor)) {
            return null;
        }
        try {
            Map<String, String> parsed = OBJECT_MAPPER.readValue(cursor, new TypeReference<>() { });
            return normalizeId(parsed.get("id"));
        } catch (Exception ignored) {
            return normalizeId(cursor);
        }
    }

    private Comparator<EventDto> listItemComparator() {
        return Comparator.comparing((EventDto item) -> toSortableDate(item.startAtIso()))
                .thenComparing(item -> safeText(item.id()));
    }

    private List<ActivityEvent> sortEventRecordsByStart(List<ActivityEvent> records) {
        if (records == null || records.isEmpty()) {
            return List.of();
        }
        return records.stream()
                .filter(Objects::nonNull)
                .map(record -> new EventRecordSortKey(
                        record,
                        toSortableDate(record.getStartAtIso()),
                        safeText(normalizeId(record.getSourceId()))))
                .sorted(Comparator.comparingLong(EventRecordSortKey::startAtMs)
                        .thenComparing(EventRecordSortKey::sourceId))
                .map(EventRecordSortKey::record)
                .toList();
    }

    static List<String> resolveEventImages(EventDetailDto request, ActivityEvent existing, boolean published) {
        List<String> previous = existing == null ? List.of() : existing.getImageUrls() != null
                ? existing.getImageUrls() : StringUtils.hasText(existing.getImageUrl())
                ? List.of(existing.getImageUrl().trim()) : List.of();
        if (published) return List.copyOf(previous);
        List<String> requested = request.imageUrls();
        if (requested == null) {
            if (request.imageUrl() == null) return List.copyOf(previous);
            requested = new ArrayList<>();
            if (StringUtils.hasText(request.imageUrl())) requested.add(request.imageUrl());
            if (previous.size() > 1) requested.addAll(previous.subList(1, previous.size()));
        }
        List<String> images = requested.stream().filter(StringUtils::hasText).map(String::trim).distinct().toList();
        if (images.size() > 5) throw new ResponseStatusException(HttpStatus.BAD_REQUEST, "At most five event images are allowed");
        return images;
    }

    private ActivityEvent cloneDocument(ActivityEvent source) {
        ActivityEvent clone = new ActivityEvent();
        BeanUtils.copyProperties(source, clone);
        clone.setImageUrls(source.getImageUrls() == null ? null : new ArrayList<>(source.getImageUrls()));
        clone.setAdmins(new ArrayList<>(normalizeIds(source.getAdmins())));
        clone.setAcceptedMemberUserIds(new ArrayList<>(normalizeIds(source.getAcceptedMemberUserIds())));
        clone.setPendingMemberUserIds(new ArrayList<>(normalizeIds(source.getPendingMemberUserIds())));
        clone.setInvitedMemberUserIds(new ArrayList<>(normalizeIds(source.getInvitedMemberUserIds())));
        clone.setPendingRequestMemberUserIds(new ArrayList<>(normalizeIds(source.getPendingRequestMemberUserIds())));
        clone.setCampaignId(source.getCampaignId());
        clone.setTopics(new ArrayList<>(normalizeStrings(source.getTopics())));
        clone.setSubEventDefinitions(cloneSubEventDefinitions(source.getSubEventDefinitions()));
        clone.setSubEvents(cloneSubEvents(source.getSubEvents()));
        clone.setSlotTemplates(cloneSlotTemplates(source.getSlotTemplates()));
        clone.setUpcomingSlots(cloneSlotOccurrences(source.getUpcomingSlots()));
        clone.setPricing(clonePricing(source.getPricing()));
        clone.setPolicies(clonePolicies(source.getPolicies()));
        clone.setLocationCoordinates(cloneLocation(source.getLocationCoordinates()));
        clone.setLocationGeo(cloneGeoPoint(source.getLocationGeo()));
        return clone;
    }

    private boolean isSuppressedLifecycleStatus(String status) {
        String normalized = safeText(status);
        return ActivityEvent.STATUS_UNDER_REVIEW.equals(normalized)
                || ActivityEvent.STATUS_BLOCKED.equals(normalized)
                || ActivityEvent.STATUS_DELETED.equals(normalized)
                || ActivityEvent.STATUS_INACTIVE.equals(normalized);
    }

    private String normalizeActivityListFilter(String value) {
        String normalized = safeText(value);
        return switch (normalized) {
            case "all", "pending", "invitations", "my-events", "drafts", "trash", "watchlist" -> normalized;
            default -> "active-events";
        };
    }

    private String normalizeHostingPublicationFilter(String value) {
        return "drafts".equals(safeText(value)) ? "drafts" : "all";
    }

    private String normalizeActivitiesSecondaryFilter(String value) {
        String normalized = safeText(value);
        return switch (normalized) {
            case "past", "relevant" -> normalized;
            default -> "recent";
        };
    }

    private String normalizeActivitiesView(String value) {
        String normalized = safeText(value);
        return switch (normalized) {
            case "week", "month", "distance" -> normalized;
            default -> "day";
        };
    }

    private String normalizeActivitiesSort(String value, String view, String secondaryFilter) {
        String normalized = safeText(value);
        if (StringUtils.hasText(normalized)) {
            return normalized;
        }
        if ("distance".equals(view)) {
            return "distance";
        }
        if ("relevant".equals(secondaryFilter)) {
            return "relevance";
        }
        return "date";
    }

    private String normalizeExploreOrder(String value) {
        String normalized = safeText(value);
        return switch (normalized) {
            case "past-events", "nearby", "most-relevant", "top-rated" -> normalized;
            default -> "upcoming";
        };
    }

    private String normalizeExploreView(String value) {
        return "distance".equals(safeText(value)) ? "distance" : "day";
    }

    private String normalizeTopic(String value) {
        String normalized = safeText(value).replaceFirst("^#+\\s*", "");
        if (!StringUtils.hasText(normalized)) {
            return "";
        }
        return Normalizer.normalize(normalized.toLowerCase(Locale.ROOT), Normalizer.Form.NFD)
                .replaceAll("\\p{M}+", "")
                .trim();
    }

    private int normalizeLimit(Integer value, int fallback) {
        return Math.max(1, value == null ? fallback : value);
    }

    private int normalizePageLimit(Integer value, int fallback) {
        return Math.min(100, normalizeLimit(value, fallback));
    }











    private String firstNonBlank(String... values) {
        for (String value : values == null ? new String[0] : values) {
            String normalized = safeText(value);
            if (StringUtils.hasText(normalized)) {
                return normalized;
            }
        }
        return "";
    }

    private String resolveTelemetryEventType(EventDetailDto request) {
        if (request == null) {
            return "Organized";
        }
        String eventType = safeText(request.eventType());
        String normalizedEventType = eventType.toLowerCase(Locale.ROOT);
        if (Boolean.TRUE.equals(request.generated())) {
            return "Random";
        }
        if (normalizedEventType.contains("tournament")) {
            return "Tournament";
        }
        if (normalizedEventType.contains("recurring") || StringUtils.hasText(safeText(request.frequency()))) {
            return "Recurring";
        }
        if (Boolean.TRUE.equals(request.slotsEnabled()) || request.slotTemplates() != null && !request.slotTemplates().isEmpty()) {
            return "Multi-slot";
        }
        return StringUtils.hasText(eventType) ? eventType : "Organized";
    }

    private List<String> normalizeIds(Collection<String> values) {
        if (values == null) {
            return List.of();
        }
        LinkedHashSet<String> normalized = new LinkedHashSet<>();
        for (String value : values) {
            String id = normalizeId(value);
            if (StringUtils.hasText(id)) {
                normalized.add(id);
            }
        }
        return new ArrayList<>(normalized);
    }

    private String resolveEventOwnerUserId(ActivityEvent record) {
        if (record == null) {
            return null;
        }
        String creatorUserId = normalizeId(record.getCreatorUserId());
        if (StringUtils.hasText(creatorUserId)) {
            return creatorUserId;
        }
        return normalizeId(record.getOwnerUserId());
    }

    private double edgeWeight(String leftUserId, String rightUserId, Map<String, Double> edgeWeightsByPairKey) {
        String normalizedLeft = normalizeId(leftUserId);
        String normalizedRight = normalizeId(rightUserId);
        if (!StringUtils.hasText(normalizedLeft)
                || !StringUtils.hasText(normalizedRight)
                || normalizedLeft.equals(normalizedRight)
                || edgeWeightsByPairKey == null
                || edgeWeightsByPairKey.isEmpty()) {
            return 0d;
        }
        return Math.max(0d, Math.min(1d, edgeWeightsByPairKey.getOrDefault(pairKey(normalizedLeft, normalizedRight), 0d)));
    }

    private String pairKey(String leftUserId, String rightUserId) {
        String normalizedLeft = normalizeId(leftUserId);
        String normalizedRight = normalizeId(rightUserId);
        if (normalizedLeft == null || normalizedRight == null) {
            return null;
        }
        if (normalizedLeft.compareTo(normalizedRight) <= 0) {
            return normalizedLeft + ":" + normalizedRight;
        }
        return normalizedRight + ":" + normalizedLeft;
    }

    private List<String> normalizeStrings(Collection<String> values) {
        if (values == null) {
            return List.of();
        }
        List<String> normalized = new ArrayList<>();
        for (String value : values) {
            String text = safeText(value);
            if (StringUtils.hasText(text)) {
                normalized.add(text);
            }
        }
        return normalized;
    }

    private List<SubEventItem> cloneSubEvents(List<SubEventItem> items) {
        return items == null ? new ArrayList<>() : new ArrayList<>(items);
    }

    private List<SubEventDefinitionDto> cloneSubEventDefinitions(List<SubEventDefinitionDto> items) {
        return com.raxim.myscoutee.domain.events.mapper.ActivityEventDetailMapper.cloneSubEventDefinitions(items);
    }

    private List<SubEventItem> ensureTournamentStartReviewStage(List<SubEventItem> items, String nowIso) {
        List<SubEventItem> subEvents = cloneSubEvents(items);
        if (subEvents.isEmpty()) {
            return subEvents;
        }
        int firstTournamentIndex = -1;
        for (int index = 0; index < subEvents.size(); index += 1) {
            if (isTournamentStage(subEvents.get(index))) {
                firstTournamentIndex = index;
                break;
            }
        }
        if (firstTournamentIndex != 0) {
            return subEvents;
        }

        SubEventItem firstStage = subEvents.get(0);
        String currentStatus = normalizeStageStatus(firstStage.stageStatus());
        if (!STAGE_STATUS_ACTIVE.equals(currentStatus)) {
            return subEvents;
        }
        subEvents.set(0, copySubEventWithStageStatus(
                firstStage,
                STAGE_STATUS_START_REVIEW,
                "awaiting-tournament-start",
                firstNonBlank(nowIso, Instant.now().toString()),
                null,
                null));
        return subEvents;
    }

    private SubEventItem firstTournamentStage(List<SubEventItem> items) {
        List<SubEventItem> subEvents = cloneSubEvents(items);
        if (subEvents.isEmpty() || !isTournamentStage(subEvents.get(0))) {
            return null;
        }
        return subEvents.get(0);
    }

    private boolean isTournamentStage(SubEventItem item) {
        if (item == null || Boolean.TRUE.equals(item.optional())) {
            return false;
        }
        return autoTournamentGroupCount(item) > 0
                || "Score".equalsIgnoreCase(safeText(item.tournamentLeaderboardType()))
                || "Fifa".equalsIgnoreCase(safeText(item.tournamentLeaderboardType()));
    }

    private int autoTournamentGroupCount(SubEventItem item) {
        return autoTournamentGroupCountForIncoming(item, item == null ? 0 : safeCount(item.capacityMax()));
    }

    private int autoTournamentGroupCount(ActivityEvent event, SubEventItem targetStage) {
        return targetStage == null ? 0 : TournamentGroupCountPolicy.countForStage(
                event, targetStage, runtimeStageSequence(event));
    }

    private int autoTournamentGroupCountForIncoming(SubEventItem item, int incomingCapacityMax) {
        if (item == null) {
            return 0;
        }
        return TournamentGroupCountPolicy.countForIncoming(
                item.tournamentGroupCapacityMin(),
                item.tournamentGroupCapacityMax(),
                incomingCapacityMax,
                item.capacityMax());
    }

    private boolean hasTournamentStageConfig(SubEventItem item) {
        return item != null
                && !Boolean.TRUE.equals(item.optional())
                && (safeCount(item.tournamentGroupCapacityMin()) > 0
                        || safeCount(item.tournamentGroupCapacityMax()) > 0
                        || "Score".equalsIgnoreCase(safeText(item.tournamentLeaderboardType()))
                        || "Fifa".equalsIgnoreCase(safeText(item.tournamentLeaderboardType())));
    }

    private boolean sameStage(SubEventItem left, SubEventItem right) {
        if (left == null || right == null) {
            return false;
        }
        String leftId = normalizeId(left.id());
        String rightId = normalizeId(right.id());
        return StringUtils.hasText(leftId) && leftId.equals(rightId);
    }

    private int safeCount(Integer value) {
        return Math.max(0, value == null ? 0 : value);
    }

    private SubEventItem findSubEvent(ActivityEvent event, String subEventId) {
        String normalizedSubEventId = normalizeId(subEventId);
        if (event == null || !StringUtils.hasText(normalizedSubEventId)) {
            return null;
        }
        for (SubEventItem item : runtimeStageSequence(event)) {
            if (item != null && normalizedSubEventId.equals(normalizeId(item.id()))) {
                return item;
            }
        }
        return null;
    }

    private List<SubEventItem> runtimeStageSequence(ActivityEvent event) {
        return activityEventSubEventsMapper.runtimeStages(event);
    }

    private String normalizeSubEventDefinitionTiming(String value) {
        String normalized = safeText(value).toLowerCase(Locale.ROOT);
        if ("before".equals(normalized)) {
            return "Before";
        }
        if ("during".equals(normalized)) {
            return "During";
        }
        if ("after".equals(normalized)) {
            return "After";
        }
        return "During";
    }

    private List<SubEventDefinitionTimelineEntry> subEventDefinitionTimeline(List<SubEventDefinitionDto> items) {
        return items == null || items.isEmpty() ? List.of()
                : ActivityEventSubEventsMapper.subEventDefinitionTimeline(items);
    }

    private long subEventDefinitionsDurationMinutes(List<SubEventDefinitionDto> items) {
        long maxEndOffset = 0L;
        for (SubEventDefinitionTimelineEntry entry : subEventDefinitionTimeline(items)) {
            maxEndOffset = Math.max(maxEndOffset, (long) entry.startOffsetMinutes() + entry.durationMinutes());
        }
        return maxEndOffset;
    }

    private List<SubEventDefinitionDto> slotTemplateSubEventDefinitions(ActivityEvent parent, EventSlotTemplateDto template) {
        if (!Boolean.TRUE.equals(parent.getSubEventsEnabled())) {
            return List.of();
        }
        List<SubEventDefinitionDto> overrideDefinitions = cloneSubEventDefinitions(template == null ? null : template.subEventDefinitions());
        return overrideDefinitions.isEmpty()
                ? cloneSubEventDefinitions(parent.getSubEventDefinitions())
                : overrideDefinitions;
    }



    private List<EventSlotTemplateDto> cloneSlotTemplates(List<EventSlotTemplateDto> items) {
        return com.raxim.myscoutee.domain.events.mapper.ActivityEventDetailMapper.cloneSlotTemplates(items);
    }

    private List<EventSlotOccurrenceDto> cloneSlotOccurrences(List<EventSlotOccurrenceDto> items) {
        return items == null ? new ArrayList<>() : new ArrayList<>(items);
    }

    private PricingConfigDto clonePricing(PricingConfigDto pricing) {
        return pricing;
    }

    private List<PolicyItemDto> clonePolicies(List<PolicyItemDto> policies) {
        if (policies == null) {
            return new ArrayList<>();
        }
        List<PolicyItemDto> normalized = new ArrayList<>();
        for (int index = 0; index < policies.size(); index += 1) {
            PolicyItemDto policy = policies.get(index);
            if (policy == null) {
                continue;
            }
            String title = safeText(policy.title());
            String description = safeText(policy.description());
            if (!StringUtils.hasText(title) && !StringUtils.hasText(description)) {
                continue;
            }
            String id = safeText(policy.id());
            if (!StringUtils.hasText(id)) {
                id = "policy-" + (index + 1);
            }
            normalized.add(new PolicyItemDto(
                    id,
                    StringUtils.hasText(title) ? title : "Policy " + (index + 1),
                    description,
                    !Boolean.FALSE.equals(policy.required())));
        }
        return normalized;
    }

    private boolean isGeneratedSlotRecord(ActivityEvent record) {
        return record != null
                && (Boolean.TRUE.equals(record.getGenerated())
                        || "slot".equalsIgnoreCase(safeText(record.getEventType()))
                        || StringUtils.hasText(normalizeId(record.getParentEventId())));
    }

    private boolean isRootActivityRecord(ActivityEvent record) {
        return record != null
                && !isGeneratedSlotRecord(record)
                && !"tournament-room".equalsIgnoreCase(safeText(record.getEventType()));
    }

    private boolean isSlotParentRecord(ActivityEvent record) {
        return record != null
                && Boolean.TRUE.equals(record.getSlotsEnabled())
                && !isGeneratedSlotRecord(record)
                && record.getSlotTemplates() != null
                && !record.getSlotTemplates().isEmpty();
    }

    private LocalDateTime toLocalDateTime(String value) {
        if (!StringUtils.hasText(value)) {
            return null;
        }
        try {
            return Instant.parse(value.trim()).atOffset(ZoneOffset.UTC).toLocalDateTime();
        } catch (DateTimeParseException ignored) {
            try {
                return LocalDateTime.parse(value.trim());
            } catch (DateTimeParseException secondIgnored) {
                return null;
            }
        }
    }

    private LocalDate toLocalDate(String value) {
        if (!StringUtils.hasText(value)) {
            return null;
        }
        try {
            return LocalDate.parse(value.trim());
        } catch (DateTimeParseException ignored) {
            return null;
        }
    }

    private LocalDate slotOverrideDateKey(String value) {
        return toLocalDate(value);
    }

    private LocalDate slotOccurrenceAnchorDateKey(LocalDateTime occurrenceStart, LocalDateTime templateStart, LocalDateTime parentStart) {
        if (occurrenceStart == null || templateStart == null || parentStart == null) {
            return null;
        }
        long templateOffsetMinutes = ChronoUnit.MINUTES.between(parentStart.toInstant(ZoneOffset.UTC), templateStart.toInstant(ZoneOffset.UTC));
        return occurrenceStart.minusMinutes(templateOffsetMinutes).toLocalDate();
    }

    private LocationCoordinatesDto cloneLocation(LocationCoordinatesDto value) {
        if (value == null || value.latitude() == null || value.longitude() == null) {
            return null;
        }
        return new LocationCoordinatesDto(value.latitude(), value.longitude());
    }

    private GeoJsonPoint cloneGeoPoint(GeoJsonPoint value) {
        if (value == null) {
            return null;
        }
        return new GeoJsonPoint(value.getX(), value.getY());
    }

    private LocationCoordinatesDto toLocationCoordinatesDto(com.raxim.myscoutee.domain.accounts.api.ScoringProfile.Coordinates value) {
        if (value == null || value.latitude() == null || value.longitude() == null) {
            return null;
        }
        return new LocationCoordinatesDto(value.latitude(), value.longitude());
    }

    private GeoJsonPoint toGeoPoint(LocationCoordinatesDto value) {
        if (value == null || value.latitude() == null || value.longitude() == null) {
            return null;
        }
        return new GeoJsonPoint(value.longitude(), value.latitude());
    }

    private Document toGeoJsonDocument(GeoJsonPoint value) {
        if (value == null) {
            return null;
        }
        return new Document("type", "Point")
                .append("coordinates", List.of(value.getX(), value.getY()));
    }

    private ActivityEvent readGeoOrderedDocument(Document rawDocument) {
        if (rawDocument == null) {
            return null;
        }
        Document copy = new Document(rawDocument);
        copy.remove("distanceSortValue");
        return mongoTemplate.getConverter().read(ActivityEvent.class, copy);
    }

    private Integer resolveDistanceMetersExact(LocationCoordinatesDto viewerCoordinates, ActivityEvent record) {
        return ActivityEventMapper.resolveDistanceMetersExact(viewerCoordinates, record);
    }

    private int haversineDistanceMeters(LocationCoordinatesDto from, LocationCoordinatesDto to) {
        return com.raxim.myscoutee.common.util.DistanceUtil.haversineMeters(
                from.latitude(), from.longitude(), to.latitude(), to.longitude());
    }

    private long toSortableDate(String value) {
        return com.raxim.myscoutee.common.util.TimeValues.sortableDate(value);
    }

    private long dateOnly(long timestamp) {
        if (timestamp <= 0L) {
            return 0L;
        }
        return Instant.ofEpochMilli(timestamp).atZone(ZoneOffset.UTC).toLocalDate().atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli();
    }

    private String normalizeDateTime(String value, String fallback) {
        if (!StringUtils.hasText(value)) {
            return StringUtils.hasText(fallback) ? fallback : Instant.now().toString();
        }
        String normalized = value.trim();
        try {
            return Instant.parse(normalized).toString();
        } catch (DateTimeParseException ignored) {
            try {
                return LocalDateTime.parse(normalized).toInstant(ZoneOffset.UTC).toString();
            } catch (DateTimeParseException secondIgnored) {
                return normalized;
            }
        }
    }

    private String normalizeEventFrequency(String value) {
        String normalized = safeText(value).toLowerCase();
        return switch (normalized) {
            case "custom" -> "Custom";
            case "daily" -> "Daily";
            case "weekly" -> "Weekly";
            case "bi-weekly", "biweekly" -> "Bi-weekly";
            case "monthly" -> "Monthly";
            case "yearly", "annual", "annually" -> "Yearly";
            default -> "One-time";
        };
    }

    private String normalizeEventMode(String value) {
        if ("tournament".equalsIgnoreCase(safeText(value))) {
            return "Tournament";
        }
        return "mingle".equalsIgnoreCase(safeText(value)) ? "Mingle" : "Casual";
    }

    private MingleConfigurationDto normalizeMingleConfiguration(MingleConfigurationDto value) {
        if (value == null) {
            return null;
        }
        MingleConfigurationDto source = value;
        return new MingleConfigurationDto(
                clampInteger(source.groupSize(), 2, 20, 4),
                clampInteger(source.plannedRounds(), 1, 100, 4),
                clampInteger(source.roundDurationMinutes(), 1, 240, 20),
                clampInteger(source.breakDurationMinutes(), 0, 60, 5),
                source.requireGenderBalance() == null || source.requireGenderBalance());
    }

    private MingleConfigurationDto mergePublishedMingleConfiguration(
            String eventId,
            MingleConfigurationDto existing,
            MingleConfigurationDto requested) {
        MingleConfigurationDto current = normalizeMingleConfiguration(existing);
        MingleConfigurationDto candidate = normalizeMingleConfiguration(requested);
        if (current == null) {
            return candidate;
        }
        if (candidate == null) {
            return current;
        }
        return new MingleConfigurationDto(
                current.groupSize(),
                Math.max(minimumMinglePlannedRounds(eventId), candidate.plannedRounds()),
                current.roundDurationMinutes(),
                current.breakDurationMinutes(),
                current.requireGenderBalance());
    }

    private int minimumMinglePlannedRounds(String eventId) {
        ActivityMingleSession session = activityMingleSessionsRepository
                .findByEventId(normalizeId(eventId))
                .orElse(null);
        return session == null
                ? 1
                : clampInteger(session.getCurrentRoundNumber(), 1, 100, 1);
    }

    private int clampInteger(Integer value, int min, int max, int fallback) {
        int normalized = value == null ? fallback : value;
        return Math.max(min, Math.min(max, normalized));
    }

    private String resolveCreatorName(String requestedName, DiscoveryProfile creator) {
        if (StringUtils.hasText(requestedName)) {
            return requestedName.trim();
        }
        return creator == null ? "" : safeText(creator.getName());
    }

    private String resolveCreatorInitials(String requestedInitials, DiscoveryProfile creator, String requestedName) {
        if (StringUtils.hasText(requestedInitials)) {
            return requestedInitials.trim();
        }
        String name = resolveCreatorName(requestedName, creator);
        if (!StringUtils.hasText(name)) {
            return "U";
        }
        String[] words = name.trim().split("\\s+");
        if (words.length == 1) {
            return words[0].substring(0, Math.min(2, words[0].length())).toUpperCase();
        }
        return ("" + words[0].charAt(0) + words[1].charAt(0)).toUpperCase();
    }

    private String resolveCreatorGender(String requestedGender, DiscoveryProfile creator) {
        if (StringUtils.hasText(requestedGender)) {
            return requestedGender.trim();
        }
        return creator == null ? "man" : safeText(creator.getGender());
    }

    private String resolveCreatorCity(String requestedCity, DiscoveryProfile creator) {
        if (StringUtils.hasText(requestedCity)) {
            return requestedCity.trim();
        }
        return creator == null ? "" : safeText(creator.getCity());
    }

    private String resolveVisibility(String requestedVisibility, ActivityEvent existing) {
        if (StringUtils.hasText(requestedVisibility)) {
            return requestedVisibility.trim();
        }
        if (existing != null && StringUtils.hasText(existing.getVisibility())) {
            return existing.getVisibility();
        }
        return "Public";
    }

    private String resolveBlindMode(String requestedBlindMode, ActivityEvent existing) {
        if (StringUtils.hasText(requestedBlindMode)) {
            return requestedBlindMode.trim();
        }
        if (existing != null && StringUtils.hasText(existing.getBlindMode())) {
            return existing.getBlindMode();
        }
        return "Open Event";
    }

    private static <T> List<T> concat(List<T> first, List<T> second) {
        List<T> merged = new ArrayList<>(first.size() + second.size());
        merged.addAll(first);
        merged.addAll(second);
        return merged;
    }

    private List<ActivityEvent> uniqueEventRecords(List<ActivityEvent> records) {
        Map<String, ActivityEvent> unique = new LinkedHashMap<>();
        for (ActivityEvent record : records == null ? List.<ActivityEvent>of() : records) {
            String sourceId = normalizeId(record == null ? null : record.getSourceId());
            if (StringUtils.hasText(sourceId)) {
                unique.putIfAbsent(sourceId, record);
            }
        }
        return new ArrayList<>(unique.values());
    }

    private record CheckoutSlotPricing(
            double amount,
            String currency,
            List<EventCheckoutPricingSummaryRowDto> rows) {
    }

    private static final class CheckoutSlotDayAccumulator {
        private int slotCount;
        private int availableSlots;
        private boolean bookedByViewer;
        private double lowestAmount = Double.MAX_VALUE;
        private String currency;

        CheckoutSlotDayAccumulator(String currency) {
            this.currency = StringUtils.hasText(currency) ? currency : "USD";
        }

        void add(EventCheckoutSlotDto slot) {
            if (slot == null) {
                return;
            }
            slotCount += 1;
            int slotAvailable = Math.max(0, slot.availableSlots() == null ? 0 : slot.availableSlots());
            availableSlots += slotAvailable;
            bookedByViewer = bookedByViewer || Boolean.TRUE.equals(slot.bookedByViewer());
            if (slotAvailable > 0) {
                double amount = slot.amount() == null ? 0d : Math.max(0d, slot.amount());
                lowestAmount = Math.min(lowestAmount, amount);
            }
            if (StringUtils.hasText(slot.currency())) {
                currency = slot.currency();
            }
        }

        EventCheckoutSlotDayDto toDto(String dateKey) {
            return new EventCheckoutSlotDayDto(
                    dateKey,
                    slotCount,
                    availableSlots,
                    bookedByViewer,
                    lowestAmount == Double.MAX_VALUE ? 0d : lowestAmount,
                    currency);
        }
    }

    private record ViewerContext(
            String userId,
            DiscoveryProfile user,
            LocationCoordinatesDto locationCoordinates,
            int affinity) {
    }

    private record StageActionTarget(
            String action,
            String nextStatus,
            String reason) {
    }

    private record TournamentResultSummary(List<String> winnerUserIds, List<String> winnerNames, List<String> participants) {
        private static TournamentResultSummary empty() {
            return new TournamentResultSummary(List.of(), List.of(), null);
        }

        private List<String> normalizedWinnerUserIds() {
            return winnerUserIds == null
                    ? List.of()
                    : winnerUserIds.stream()
                            .map(value -> value == null ? "" : value.trim())
                            .filter(StringUtils::hasText)
                            .distinct()
                            .toList();
        }

        private String shortWinnerSummary() {
            List<String> names = normalizedWinnerNames();
            if (names.isEmpty()) {
                return "";
            }
            String prefix = names.size() == 1 ? "Winner: " : "Winners: ";
            if (names.size() <= 3) {
                return prefix + String.join(", ", names);
            }
            return prefix + String.join(", ", names.subList(0, 3)) + " and " + (names.size() - 3) + " more";
        }

        private List<String> normalizedWinnerNames() {
            return winnerNames == null
                    ? List.of()
                    : winnerNames.stream()
                            .map(value -> value == null ? "" : value.trim())
                            .filter(StringUtils::hasText)
                            .distinct()
                            .toList();
        }
    }

    private record EventDefinitionChangeSummary(
            boolean changed,
            Set<String> removedSubEventIds,
            List<String> reasons) {
    }

    private record EventProjection(
            ActivityEvent record,
            EventDto item,
            int distanceMeters,
            double boostValue,
            long startAtMs,
            long endAtMs,
            long dayMs,
            long boostAffinityRank,
            int affinityGap,
            int ratingValue,
            boolean past) {
    }

    private record EventRecordSortKey(ActivityEvent record, long startAtMs, String sourceId) {
    }

    private record EventQueryContext(
            List<ActivityEvent> allEvents,
            List<ActivityEvent> mergedEvents,
            Map<String, ActivitiesMembersService.OwnerMembersSnapshot> snapshotsBySourceId,
            Set<String> trackedEventSourceIds,
            Map<String, String> trackedEventStatusesBySourceId,
            Map<String, String> checkoutResultStatesBySourceId,
            Set<String> pendingPaymentEventSourceIds,
            Map<String, Double> edgeWeightsByPairKey,
            Map<String, String> creatorAvatarUrlsByUserId,
            Map<String, Integer> resourcePendingReadBySourceId,
            Set<String> watchedEventSourceIds,
            Map<String, String> checkoutPendingReasonsBySourceId) {
        private EventQueryContext(
                List<ActivityEvent> allEvents, List<ActivityEvent> mergedEvents,
                Map<String, ActivitiesMembersService.OwnerMembersSnapshot> snapshotsBySourceId,
                Set<String> trackedEventSourceIds, Map<String, String> trackedEventStatusesBySourceId,
                Map<String, String> checkoutResultStatesBySourceId, Set<String> pendingPaymentEventSourceIds,
                Map<String, Double> edgeWeightsByPairKey, Map<String, String> creatorAvatarUrlsByUserId,
                Map<String, Integer> resourcePendingReadBySourceId, Set<String> watchedEventSourceIds) {
            this(allEvents, mergedEvents, snapshotsBySourceId, trackedEventSourceIds, trackedEventStatusesBySourceId,
                    checkoutResultStatesBySourceId, pendingPaymentEventSourceIds, edgeWeightsByPairKey,
                    creatorAvatarUrlsByUserId, resourcePendingReadBySourceId, watchedEventSourceIds, Map.of());
        }

        private EventQueryContext withCheckoutPendingReasons(Map<String, String> reasons) {
            return new EventQueryContext(allEvents, mergedEvents, snapshotsBySourceId, trackedEventSourceIds,
                    trackedEventStatusesBySourceId, checkoutResultStatesBySourceId, pendingPaymentEventSourceIds,
                    edgeWeightsByPairKey, creatorAvatarUrlsByUserId, resourcePendingReadBySourceId,
                    watchedEventSourceIds, reasons);
        }

        private EventQueryContext(
                List<ActivityEvent> allEvents,
                List<ActivityEvent> mergedEvents,
                Map<String, ActivitiesMembersService.OwnerMembersSnapshot> snapshotsBySourceId,
                Set<String> trackedEventSourceIds,
                Map<String, String> trackedEventStatusesBySourceId,
                Set<String> pendingPaymentEventSourceIds,
                Map<String, Double> edgeWeightsByPairKey) {
            this(
                    allEvents,
                    mergedEvents,
                    snapshotsBySourceId,
                    trackedEventSourceIds,
                    trackedEventStatusesBySourceId,
                    Map.of(),
                    pendingPaymentEventSourceIds,
                    edgeWeightsByPairKey,
                    Map.of(),
                    Map.of(),
                    Set.of());
        }

        private EventQueryContext(
                List<ActivityEvent> allEvents,
                List<ActivityEvent> mergedEvents,
                Map<String, ActivitiesMembersService.OwnerMembersSnapshot> snapshotsBySourceId,
                Set<String> trackedEventSourceIds,
                Map<String, String> trackedEventStatusesBySourceId,
                Set<String> pendingPaymentEventSourceIds,
                Map<String, Double> edgeWeightsByPairKey,
                Set<String> watchedEventSourceIds) {
            this(
                    allEvents,
                    mergedEvents,
                    snapshotsBySourceId,
                    trackedEventSourceIds,
                    trackedEventStatusesBySourceId,
                    Map.of(),
                    pendingPaymentEventSourceIds,
                    edgeWeightsByPairKey,
                    Map.of(),
                    Map.of(),
                    watchedEventSourceIds);
        }

        private EventQueryContext(
                List<ActivityEvent> allEvents,
                List<ActivityEvent> mergedEvents,
                Map<String, ActivitiesMembersService.OwnerMembersSnapshot> snapshotsBySourceId,
                Set<String> trackedEventSourceIds,
                Map<String, String> trackedEventStatusesBySourceId,
                Map<String, String> checkoutResultStatesBySourceId,
                Set<String> pendingPaymentEventSourceIds,
                Map<String, Double> edgeWeightsByPairKey) {
            this(
                    allEvents,
                    mergedEvents,
                    snapshotsBySourceId,
                    trackedEventSourceIds,
                    trackedEventStatusesBySourceId,
                    checkoutResultStatesBySourceId,
                    pendingPaymentEventSourceIds,
                    edgeWeightsByPairKey,
                    Map.of(),
                    Map.of(),
                    Set.of());
        }

        private EventQueryContext(
                List<ActivityEvent> allEvents,
                List<ActivityEvent> mergedEvents,
                Map<String, ActivitiesMembersService.OwnerMembersSnapshot> snapshotsBySourceId,
                Set<String> trackedEventSourceIds,
                Map<String, String> trackedEventStatusesBySourceId,
                Map<String, String> checkoutResultStatesBySourceId,
                Set<String> pendingPaymentEventSourceIds,
                Map<String, Double> edgeWeightsByPairKey,
                Set<String> watchedEventSourceIds) {
            this(
                    allEvents,
                    mergedEvents,
                    snapshotsBySourceId,
                    trackedEventSourceIds,
                    trackedEventStatusesBySourceId,
                    checkoutResultStatesBySourceId,
                    pendingPaymentEventSourceIds,
                    edgeWeightsByPairKey,
                    Map.of(),
                    Map.of(),
                    watchedEventSourceIds);
        }

        private EventQueryContext(
                List<ActivityEvent> allEvents,
                List<ActivityEvent> mergedEvents,
                Map<String, ActivitiesMembersService.OwnerMembersSnapshot> snapshotsBySourceId,
                Set<String> trackedEventSourceIds,
                Map<String, String> trackedEventStatusesBySourceId,
                Map<String, String> checkoutResultStatesBySourceId,
                Set<String> pendingPaymentEventSourceIds,
                Map<String, Double> edgeWeightsByPairKey,
                Map<String, String> creatorAvatarUrlsByUserId) {
            this(
                    allEvents,
                    mergedEvents,
                    snapshotsBySourceId,
                    trackedEventSourceIds,
                    trackedEventStatusesBySourceId,
                    checkoutResultStatesBySourceId,
                    pendingPaymentEventSourceIds,
                    edgeWeightsByPairKey,
                    creatorAvatarUrlsByUserId,
                    Map.of(),
                    Set.of());
        }
    }
}
