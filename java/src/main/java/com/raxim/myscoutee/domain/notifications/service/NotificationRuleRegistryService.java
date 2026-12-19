package com.raxim.myscoutee.domain.notifications.service;

import com.raxim.myscoutee.domain.administration.api.OperationalTelemetry;
import com.raxim.myscoutee.domain.notifications.api.NotificationJobs;
import com.raxim.myscoutee.domain.notifications.repository.NotificationRuleConfigsRepository;
import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.stereotype.Service;
import com.raxim.myscoutee.domain.notifications.document.NotificationRuleConfig;
import java.time.Instant;
import java.util.Set;
import org.springframework.data.mongodb.core.FindAndModifyOptions;
import org.springframework.data.mongodb.core.query.Criteria;
import org.springframework.data.mongodb.core.query.Query;
import org.springframework.data.mongodb.core.query.Update;
import org.springframework.util.StringUtils;

@Service
public class NotificationRuleRegistryService extends NotificationRuleRegistry implements NotificationJobs {
    private static final Set<String> SCHEDULED_EVENT_RULES = Set.of(
            RULE_EVENT_RANDOM_GROUPS,
            RULE_EVENT_AUTO_INVITER,
            RULE_EVENT_TOURNAMENT_REVIEW,
            RULE_EVENT_COUNTER_EXPIRY,
            RULE_EVENT_CHECKOUT_BASKET_PURGE);

    public NotificationRuleRegistryService(
            NotificationRuleConfigsRepository notificationRuleConfigsRepository,
            AdminNotificationSocketSessionRegistry socketSessionRegistry,
            MongoTemplate mongoTemplate,
            OperationalTelemetry adminTelemetryService) {
        super(notificationRuleConfigsRepository, socketSessionRegistry, mongoTemplate, adminTelemetryService);
    }

    @Override public boolean hasEnabledScheduledEventRule() {
        return hasEnabledScheduledRule(SCHEDULED_EVENT_RULES);
    }

    @Override protected Update beginRunUpdate() {
        return super.beginRunUpdate().unset("runState.lastRetryAttempt");
    }

    @Override protected Boolean resolveAdminManageable(NotificationRuleConfig source, NotificationRuleConfig target) {
        if (source != null && source.getAdminManageable() != null || target != null && target.getAdminManageable() != null) {
            return super.resolveAdminManageable(source, target);
        }
        String key = safeText(source == null ? null : source.getRuleKey());
        if (!StringUtils.hasText(key)) key = safeText(target == null ? null : target.getRuleKey());
        return SCHEDULED_EVENT_RULES.contains(key);
    }

    @Override public synchronized void recordRetryOutcome(RetryOutcome outcome) {
        if (outcome == null || outcome.originalStartedAt() == null || outcome.attemptCount() < 2
                || outcome.attemptCount() > 3 || outcome.status() == null || !java.util.Set.of("completed", "failed", "retry").contains(outcome.status()))
            throw new IllegalArgumentException("Invalid retry outcome");
        String started = outcome.originalStartedAt().toString();
        String id = "retry:" + started + ":" + outcome.attemptCount();
        String status = "completed".equals(outcome.status()) ? "completed" : "failed";
        Instant now = Instant.now();
        var history = runHistoryEntry(false, started, now.toString(),
                Math.max(0, java.time.Duration.between(outcome.originalStartedAt(), now).toMillis()),
                "completed".equals(status) ? 1 : 0, status, outcome.detail(), "outbound-retry");
        history.setId(id);
        // Retrying a lost receipt cannot duplicate history. Older deliveries cannot overwrite a newer run.
        mongoTemplate.updateFirst(Query.query(new Criteria().andOperator(ruleCriteria(outcome.ruleKey()),
                        Criteria.where("runHistory.id").ne(id))),
                new Update().push("runHistory").atPosition(0).slice(RUN_HISTORY_LIMIT).each(history), NotificationRuleConfig.class);
        var saved = mongoTemplate.findAndModify(Query.query(new Criteria().andOperator(ruleCriteria(outcome.ruleKey()),
                        Criteria.where("runState.startedAtIso").is(started),
                        new Criteria().orOperator(Criteria.where("runState.lastRetryAttempt").exists(false),
                                Criteria.where("runState.lastRetryAttempt").lt(outcome.attemptCount())))),
                new Update().set("runState.lastRetryAttempt", outcome.attemptCount())
                        .set("runState.currentStatus", status).set("runState.lastRunStatus", status)
                        .set("runState.lastRunDetail", outcome.detail()).set("runState.progressDetail", outcome.detail())
                        .set("runState.finishedAtIso", now.toString()).set("runState.progressPercent", 100),
                FindAndModifyOptions.options().returnNew(true), NotificationRuleConfig.class);
        if (saved != null) socketSessionRegistry.broadcastRuleRuntime(saved);
    }
}
