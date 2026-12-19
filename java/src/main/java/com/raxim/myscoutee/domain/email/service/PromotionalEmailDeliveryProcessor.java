package com.raxim.myscoutee.domain.email.service;

import com.raxim.myscoutee.domain.email.api.EmailSendResult;

import com.raxim.myscoutee.domain.email.api.EmailSendRequest;

import java.time.Instant;
import java.util.List;
import java.util.Map;

import org.slf4j.Logger;
import org.slf4j.LoggerFactory;
import org.springframework.data.domain.Sort;
import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.data.mongodb.core.query.Criteria;
import org.springframework.data.mongodb.core.query.Query;
import org.springframework.stereotype.Service;

import com.raxim.myscoutee.domain.email.config.EmailProperties;
import com.raxim.myscoutee.domain.email.document.EmailOutboxItem;
import org.springframework.data.mongodb.core.FindAndModifyOptions;
import org.springframework.data.mongodb.core.query.Update;

@Service
public class PromotionalEmailDeliveryProcessor {
    private final com.raxim.myscoutee.domain.notifications.api.NotificationJobs groupRules;
    private final com.raxim.myscoutee.domain.platform.api.JobAudience jobGroupScope;
    private final com.raxim.myscoutee.common.config.mongo.ScheduledMongoSessionRunner groupDatabases;

    private static final Logger LOGGER = LoggerFactory.getLogger(PromotionalEmailDeliveryProcessor.class);
    private static final String UPDATED_BY = "email-delivery";

    private final EmailProperties emailProperties;
    private final MongoTemplate mongoTemplate;
    private final EmailProviderGateway emailProviderGateway;

    public PromotionalEmailDeliveryProcessor(
            EmailProperties emailProperties,
            MongoTemplate mongoTemplate,
            EmailProviderGateway emailProviderGateway,
            com.raxim.myscoutee.domain.notifications.api.NotificationJobs groupRules,
            com.raxim.myscoutee.domain.platform.api.JobAudience jobGroupScope,
            com.raxim.myscoutee.common.config.mongo.ScheduledMongoSessionRunner groupDatabases) {
        this.groupRules = groupRules;
        this.jobGroupScope = jobGroupScope;
        this.groupDatabases = groupDatabases;

        this.emailProperties = emailProperties;
        this.mongoTemplate = mongoTemplate;
        this.emailProviderGateway = emailProviderGateway;
    }

    public void processScheduledPromotionalEmails() {
        groupDatabases.runAcrossConfiguredDatabases(() -> groupRules.runScheduledGroups("promotional-email-delivery", this::processScheduledPromotionalEmailsInGroup));
    }

    @org.springframework.beans.factory.annotation.Autowired
    void watchDeliveries(com.raxim.myscoutee.common.config.mongo.MongoChangeStreamService changes) {
        changes.watch("promotional-email-delivery", java.util.Set.of("emailOutbox", "notificationRuleConfigs"),
                java.util.Set.of("status", "scheduledAt", "enabled", "timing", "scheduleSlots"), () -> {
                    if (!emailProperties.isEnabled()) return null;
                    Instant recovery = recoverInterrupted(Instant.now());
                    var query = Query.query(Criteria.where("status").is(EmailOutboxStatus.PENDING).and("scheduledAt").ne(null))
                            .with(Sort.by("scheduledAt"));
                    var first = mongoTemplate.findOne(query, EmailOutboxItem.class);
                    if (first == null) return recovery;
                    groupRules.runScheduledGroups("promotional-email-delivery", this::processScheduledPromotionalEmailsInGroup);
                    first = mongoTemplate.findOne(query, EmailOutboxItem.class);
                    if (first == null) return recovery;
                    Instant due = Instant.parse(first.getScheduledAt());
                    Instant retry = Instant.now().plusSeconds(60);
                    Instant next = due.isAfter(retry) ? due : retry;
                    return recovery != null && recovery.isBefore(next) ? recovery : next;
                });
    }

    // A worker can exit after the provider accepted a request. Never resend an ambiguous delivery.
    Instant recoverInterrupted(Instant now) {
        Query sending = Query.query(Criteria.where("status").is(EmailOutboxStatus.SENDING))
                .with(Sort.by("updatedDate"));
        sending.fields().include("updatedDate");
        var first = mongoTemplate.findOne(sending, EmailOutboxItem.class);
        if (first == null) return null;
        Criteria stale = Criteria.where("status").is(EmailOutboxStatus.SENDING).and("updatedDate");
        try {
            Instant deadline = Instant.parse(first.getUpdatedDate() == null ? "" : first.getUpdatedDate()).plusSeconds(120);
            if (deadline.isAfter(now)) return deadline;
            stale.lte(now.minusSeconds(120).toString());
        } catch (java.time.format.DateTimeParseException invalidStart) {
            stale.is(first.getUpdatedDate());
        }
        mongoTemplate.updateMulti(Query.query(stale),
                new Update().set("status", EmailOutboxStatus.UNKNOWN).set("updatedDate", now.toString())
                        .set("updatedUser", UPDATED_BY), EmailOutboxItem.class);
        return now.plusSeconds(120);
    }

    private void processScheduledPromotionalEmailsInGroup() {
        if (!emailProperties.isEnabled()) {
            return;
        }
        int sent = processPendingDeliveries();
        if (sent > 0) {
            LOGGER.info("Sent {} promotional email(s).", sent);
        }
    }

    public int processPendingDeliveries() {
        if (!emailProperties.isEnabled()) {
            return 0;
        }

        List<EmailOutboxItem> pendingItems = loadPendingItems(
                Instant.now().toString(),
                Math.max(1, emailProperties.getPromotions().getDeliveryBatchSize()));
        int sentCount = 0;
        for (var candidate : pendingItems) {
            if (Thread.currentThread().isInterrupted()) break;
            String startedAtIso = Instant.now().toString();
            var claim = Query.query(Criteria.where("_id").is(candidate.getId())
                    .and("baseGroupId").is(com.raxim.myscoutee.domain.platform.api.JobGroupContext.groupId())
                    .and("status").is(EmailOutboxStatus.PENDING).and("scheduledAt").lte(startedAtIso));
            var item = mongoTemplate.findAndModify(claim, new Update().set("status", EmailOutboxStatus.SENDING)
                            .set("updatedDate", startedAtIso).set("updatedUser", UPDATED_BY).inc("attemptCount", 1),
                    FindAndModifyOptions.options().returnNew(true), EmailOutboxItem.class);
            if (item == null) continue;

            EmailSendResult sendResult;
            try {
                sendResult = emailProviderGateway.send(new EmailSendRequest(
                        safeText(item.getRecipientEmail()),
                        safeText(item.getRecipientName()),
                        safeText(item.getSubject()),
                        item.getHtmlBody(),
                        item.getTextBody(),
                        emailProperties.getFromEmail(),
                        firstNonBlank(
                                item.getTemplateVariables() == null
                                        ? null
                                        : item.getTemplateVariables()
                                                .get("product_name"),
                                emailProperties.getFromName()),
                        emailProperties.getReplyTo(),
                        safeText(item.getCategory()),
                        Map.of(
                                "ruleKey", safeText(item.getRuleKey()),
                                "templateKey", safeText(item.getTemplateKey()),
                                "userId", safeText(item.getUserId()))));
            } catch (Exception exception) {
                sendResult = EmailSendResult.unknown(exception.getMessage());
            }

            String finishedAtIso = Instant.now().toString();
            var result = new Update().set("provider", emailProviderGateway.currentProviderKey())
                    .set("updatedDate", finishedAtIso).set("updatedUser", UPDATED_BY).set("errorMessage", "");
            if (sendResult.suppressed()) {
                result.set("status", EmailOutboxStatus.UNSUBSCRIBED);
            } else if (sendResult.accepted()) {
                result.set("status", EmailOutboxStatus.SENT).set("sentDate", finishedAtIso)
                        .set("providerMessageId", safeText(sendResult.providerMessageId()));
                sentCount++;
            } else {
                result.set("status", sendResult.outcomeUnknown() ? EmailOutboxStatus.UNKNOWN : EmailOutboxStatus.FAILED)
                        .set("errorMessage", safeText(sendResult.errorMessage()));
            }
            mongoTemplate.updateFirst(Query.query(Criteria.where("_id").is(item.getId())
                    .and("status").is(EmailOutboxStatus.SENDING).and("updatedDate").is(startedAtIso)), result, EmailOutboxItem.class);
        }
        return sentCount;
    }

    private List<EmailOutboxItem> loadPendingItems(String nowIso, int batchSize) {
        Query query = Query.query(new Criteria().andOperator(
                Criteria.where("baseGroupId").is(com.raxim.myscoutee.domain.platform.api.JobGroupContext.groupId()),
                Criteria.where("status").is(EmailOutboxStatus.PENDING),
                Criteria.where("scheduledAt").lte(nowIso)))
                .with(Sort.by(Sort.Direction.ASC, "scheduledAt", "createdDate"))
                .limit(batchSize);
        query.fields().include("_id");
        return mongoTemplate.find(query, EmailOutboxItem.class);
    }

    private String safeText(String value) {
        return value == null ? "" : value.trim();
    }

    private String firstNonBlank(String first, String second) {
        String normalized = safeText(first);
        return normalized.isEmpty() ? safeText(second) : normalized;
    }
}
