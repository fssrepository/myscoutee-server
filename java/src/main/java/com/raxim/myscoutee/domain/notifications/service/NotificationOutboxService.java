package com.raxim.myscoutee.domain.notifications.service;

import com.raxim.myscoutee.common.redis.RedisStreamRetentionService;
import com.raxim.myscoutee.domain.notifications.repository.NotificationOutboxRepository;
import com.raxim.myscoutee.domain.platform.api.NotificationPolicy;
import org.springframework.beans.factory.ObjectProvider;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.data.redis.core.StringRedisTemplate;
import org.springframework.stereotype.Service;
import com.raxim.myscoutee.domain.platform.api.JobAudience;
import com.raxim.myscoutee.domain.platform.api.JobGroupContext;
import com.raxim.myscoutee.domain.notifications.document.NotificationOutboxItem;
import java.util.List;
import java.util.Map;
import java.util.Optional;

@Service
public class NotificationOutboxService extends NotificationOutbox {
    @Autowired
    public NotificationOutboxService(
            NotificationOutboxRepository notificationOutboxRepository,
            ObjectProvider<StringRedisTemplate> stringRedisTemplateProvider,
            NotificationPolicy platformParametersService,
            RedisStreamRetentionService redisStreamRetentionService,
            ObjectProvider<UserNotificationService> userNotificationServiceProvider) {
        super(notificationOutboxRepository, stringRedisTemplateProvider, platformParametersService,
                redisStreamRetentionService, userNotificationServiceProvider);
    }

    public NotificationOutboxService(
            NotificationOutboxRepository notificationOutboxRepository,
            ObjectProvider<StringRedisTemplate> stringRedisTemplateProvider,
            NotificationPolicy platformParametersService,
            RedisStreamRetentionService redisStreamRetentionService) {
        this(
                notificationOutboxRepository,
                stringRedisTemplateProvider,
                platformParametersService,
                redisStreamRetentionService,
                null);
    }

    NotificationOutboxService(
            NotificationOutboxRepository notificationOutboxRepository,
            ObjectProvider<StringRedisTemplate> stringRedisTemplateProvider,
            NotificationPolicy platformParametersService) {
        this(notificationOutboxRepository, stringRedisTemplateProvider, platformParametersService, null);
    }

    NotificationOutboxService(NotificationOutboxRepository notificationOutboxRepository) {
        this(notificationOutboxRepository, null, null, null);
    }

    private com.raxim.myscoutee.common.config.mongo.AdminProjectionSignalOutbox adminSignals;

    @org.springframework.beans.factory.annotation.Autowired
    void watchAdminProjectionInputs(org.springframework.data.mongodb.core.MongoTemplate signalMongo,
            com.raxim.myscoutee.common.config.mongo.MongoChangeStreamService changes,
            com.raxim.myscoutee.common.config.mongo.ScheduledMongoSessionRunner databases,
            com.raxim.myscoutee.domain.administration.api.OperationalTelemetry admin,
            com.raxim.myscoutee.domain.notifications.api.NotificationJobs jobs,
            com.raxim.myscoutee.common.delivery.OutboundRetryWorker retryWorker) {
        adminSignals = new com.raxim.myscoutee.common.config.mongo.AdminProjectionSignalOutbox(signalMongo, changes, databases, admin, "notifications",
                com.raxim.myscoutee.domain.notifications.document.NotificationAdminSignalOutbox.class, jobs, retryWorker);
        adminSignals.watch("notifications-admin-queues", java.util.Set.of("notificationOutbox"),
                java.util.Set.of(), com.raxim.myscoutee.domain.administration.api.OperationalTelemetry.ProjectionInput.QUEUES);
        adminSignals.watch("notifications-admin-jobs", java.util.Set.of("notificationRuleConfigs"),
                java.util.Set.of("baseGroupId", "ruleKey", "runState.lastRunStatus"), com.raxim.myscoutee.domain.administration.api.OperationalTelemetry.ProjectionInput.QUEUES);
    }

    @org.springframework.scheduling.annotation.Scheduled(fixedDelayString="${admin.stats.signal-push-delay-ms:3600000}", initialDelayString="${admin.stats.signal-push-delay-ms:3600000}")
    public void pushAdminProjectionSignals() { adminSignals.flush(); }

    private JobAudience jobGroupScope;

    @Autowired
    void setJobGroupScope(JobAudience jobGroupScope) {
        this.jobGroupScope = jobGroupScope;
    }

    private com.raxim.myscoutee.domain.platform.api.WorkspaceNames workspaceNames;

    @org.springframework.beans.factory.annotation.Autowired(required = false)
    void setWorkspaceNames(com.raxim.myscoutee.domain.platform.api.WorkspaceNames workspaceNames) {
        this.workspaceNames = workspaceNames;
    }

    @Override
    protected void addWorkspaceName(Map<String, String> payload, String groupId) {
        if (workspaceNames != null) workspaceNames.withWorkspaceName(groupId,
                name -> payload.put("workspaceGroupName", name));
    }

    @Override
    protected Optional<NotificationOutboxItem> enqueueByGroup(NotificationIntent intent, String operationId) {
        if (intent == null) return Optional.empty();
        var groups = jobGroupScope.usersByGroup(compactIds(intent.recipientUserIds()));
        if (groups.isEmpty()) groups.put(JobGroupContext.groupId(), List.of());
        Optional<NotificationOutboxItem> first = Optional.empty();
        for (var entry : groups.entrySet()) {
            var scoped = new NotificationIntent(intent.type(), intent.entityType(), intent.entityId(), intent.recipientScope(),
                    entry.getValue(), intent.title(), intent.body(), intent.clickUrl(), intent.iconUrl(), intent.badgeUrl(),
                    intent.tag(), intent.payload(), intent.createdUser());
            var result = JobGroupContext.call(entry.getKey(), () -> operationId == null
                    ? enqueueInGroup(scoped) : enqueueOnceInGroup(operationId, scoped));
            if (first.isEmpty()) first = result;
        }
        return first;
    }
}
