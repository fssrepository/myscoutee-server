package com.raxim.myscoutee.domain.accounts.service;

import com.raxim.myscoutee.domain.media.api.MediaCleanup;
import com.raxim.myscoutee.domain.platform.api.SchedulingPolicy;

import java.util.ArrayList;
import java.util.Collection;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;

import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.stereotype.Service;
import org.springframework.util.StringUtils;

import com.raxim.myscoutee.domain.accounts.document.AccountPurgeJob;
import com.raxim.myscoutee.domain.accounts.api.AccountPurgeActions;
import com.raxim.myscoutee.domain.accounts.api.AccountPurgeActions.Action;
import com.raxim.myscoutee.domain.accounts.api.AccountPurgeActions.Context;
import java.util.EnumMap;
import java.util.function.Consumer;
import com.raxim.myscoutee.domain.accounts.document.Users;
import com.raxim.myscoutee.domain.accounts.repository.AccountPurgeJobsRepository;
import com.raxim.myscoutee.domain.accounts.repository.UsersRepository;
import com.raxim.myscoutee.domain.operator.api.GlobalIdentityPrivacy;

@Service
public class DeletedAccountPurgeService extends DeletedAccountPurge<Users> {
    private final Map<Action, Consumer<Context>> productPurgeActions;
    private final com.raxim.myscoutee.domain.email.api.EmailPrivacy emailPrivacy;
    private GlobalIdentityPrivacy operatorGlobalIdentityService;

    public DeletedAccountPurgeService(
            UsersRepository usersRepository,
            com.raxim.myscoutee.domain.chat.api.ChatPrivacy chatPrivacy,
            List<AccountPurgeActions> productCleanup,
            AccountPurgeJobsRepository accountPurgeJobsRepository,
            MediaCleanup mediaStorageService,
            MongoTemplate mongoTemplate,
            SchedulingPolicy platformParametersService,
            com.raxim.myscoutee.domain.integrations.api.IntegrationPrivacy integrationPrivacy,
            com.raxim.myscoutee.domain.notifications.api.NotificationPrivacy notificationPrivacy,
            com.raxim.myscoutee.domain.help.api.HelpPrivacy helpPrivacy,
            com.raxim.myscoutee.domain.email.api.EmailPrivacy emailPrivacy,
            com.raxim.myscoutee.domain.platform.api.JobAudience jobGroupScope) {
        super(usersRepository, chatPrivacy, accountPurgeJobsRepository, mediaStorageService, mongoTemplate,
                platformParametersService == null ? null : platformParametersService::accountPurgeWindowDays,
                notificationPrivacy, helpPrivacy, jobGroupScope, integrationPrivacy);
        this.emailPrivacy = emailPrivacy;
        var actions = new EnumMap<Action, Consumer<Context>>(Action.class);
        for (AccountPurgeActions contributor : productCleanup) {
            contributor.accountPurgeActions().forEach((action, operation) -> {
                if (actions.putIfAbsent(action, Objects.requireNonNull(operation)) != null) {
                    throw new IllegalStateException("Duplicate account purge action: " + action);
                }
            });
        }
        this.productPurgeActions = Map.copyOf(actions);
    }

    @Autowired(required = false)
    void setOperatorGlobalIdentityService(
            GlobalIdentityPrivacy operatorGlobalIdentityService) {
        this.operatorGlobalIdentityService = operatorGlobalIdentityService;
    }

    @Override
    protected void purgeRelatedData(AccountPurgeJob job, String userId) {
        Context context = new PurgeContext(userId, job);
        markStage(job, "owned-events");
        runProductCleanup(Action.OWNED_EVENTS, context);

        markStage(job, "owned-assets");
        runProductCleanup(Action.DISCOVER_OWNED_ASSETS, context);
        runProductCleanup(Action.OWNED_ASSET_MEDIA, context);
        runProductCleanup(Action.ASSET_MEMBERSHIPS, context);
        runProductCleanup(Action.OWNED_ASSET_RECORDS, context);

        markStage(job, "memberships");
        runProductCleanup(Action.ACTIVITY_MEMBERSHIPS, context);
        runProductCleanup(Action.MANAGED_EVENT_ADMINS, context);

        markStage(job, "asset-requests");
        runProductCleanup(Action.ASSET_REQUESTS, context);

        markStage(job, "activity-resources");
        runProductCleanup(Action.ACTIVITY_RESOURCES, context);

        markStage(job, "idea-posts");
        runProductCleanup(Action.IDEA_POSTS, context);

        purgeChat(job, userId);

        markStage(job, "referenced-documents");
        purgeUserReferencedDocuments(context);

        markStage(job, "global-identity-unlink");
        if (operatorGlobalIdentityService != null) {
            operatorGlobalIdentityService.preparePurgeUnlink(userId);
        }

    }

    private void runProductCleanup(Action action, Context context) {
        Consumer<Context> operation = productPurgeActions.get(action);
        if (operation != null) operation.accept(context);
    }

    @Override
    protected void requireRecordedCleanupOwners(AccountPurgeJob job) {
        if (!job.getOwnedEventIds().isEmpty() && !productPurgeActions.containsKey(Action.OWNED_EVENTS)) {
            throw new IllegalStateException("Recorded event cleanup requires its installed owner.");
        }
        if (!job.getOwnedAssetIds().isEmpty() && !productPurgeActions.containsKey(Action.OWNED_ASSET_RECORDS)) {
            throw new IllegalStateException("Recorded asset cleanup requires its installed owner.");
        }
    }

    private final class PurgeContext implements Context {
        private final String userId;
        private final AccountPurgeJob job;
        private List<String> discoveredAssetIds = List.of();

        private PurgeContext(String userId, AccountPurgeJob job) {
            this.userId = userId;
            this.job = job;
        }

        @Override public String userId() { return userId; }
        @Override public List<String> ownedEventIds() { return job.getOwnedEventIds(); }
        @Override public List<String> ownedAssetIds() { return job.getOwnedAssetIds(); }
        @Override public List<String> discoveredAssetIds() { return discoveredAssetIds; }
        @Override public void rememberOwnedEventIds(Collection<String> ids) {
            job.setOwnedEventIds(mergeIds(job.getOwnedEventIds(), ids));
            saveJob(job);
        }
        @Override public void rememberOwnedAssetIds(Collection<String> ids) {
            discoveredAssetIds = mergeIds(List.of(), ids);
            job.setOwnedAssetIds(mergeIds(job.getOwnedAssetIds(), discoveredAssetIds));
            saveJob(job);
        }
    }

    private List<String> mergeIds(Collection<String> existing, Collection<String> discovered) {
        LinkedHashSet<String> ids = new LinkedHashSet<>();
        for (String id : existing == null ? List.<String>of() : existing) {
            String normalized = safeText(id);
            if (StringUtils.hasText(normalized)) {
                ids.add(normalized);
            }
        }
        for (String id : discovered == null ? List.<String>of() : discovered) {
            String normalized = safeText(id);
            if (StringUtils.hasText(normalized)) {
                ids.add(normalized);
            }
        }
        return new ArrayList<>(ids);
    }

    private void purgeUserReferencedDocuments(Context context) {
        String userId = context.userId();
        deleteDocumentsByAnyField("contactAccessOperations", List.of("actor", "target"), userId);
        runProductCleanup(Action.RATINGS, context);
        runProductCleanup(Action.EDGES, context);
        deleteDocumentsByAnyField("userFriendships", List.of("leftUserId", "rightUserId"), userId);
        deleteDocumentsByAnyField("userExperienceProfiles", List.of("userId"), userId);
        deleteDocumentsByAnyField("userFilterPreferences", List.of("userId", "createdUser", "updatedUser"), userId);
        deleteDocumentsByAnyField("userPageFilterPreferences", List.of("userId"), userId);
        integrationPrivacy.purgeParticipantData(userId);
        deleteDocumentsByAnyField("privacyConsents", List.of("userId"), userId);
        deleteDocumentsByAnyField("accountDeletionWarnings", List.of("userId"), userId);
        runProductCleanup(Action.CONTENT_FEEDBACK, context);
        runProductCleanup(Action.CONTENT_REPORTS, context);
        deleteDocumentsByAnyField("userSessionActions", List.of("userId", "createdUser", "updatedUser"), userId);
        runProductCleanup(Action.CONTENT_FEED_VIEWS, context);
        runProductCleanup(Action.PAYER_RECORDS, context);
        emailPrivacy.purgeDeliveryData(userId);
        notificationPrivacy.purgeDeliveryData(userId);
        runProductCleanup(Action.TICKET_AUDIT, context);
        runProductCleanup(Action.CONTENT_SHARE_TOKENS, context);
        runProductCleanup(Action.FEEDBACK, context);
        runProductCleanup(Action.AFFINITY_TASKS, context);
        runProductCleanup(Action.LEADERBOARD, context);
        helpPrivacy.anonymizeAuthors(userId);
        runProductCleanup(Action.SCHEDULER_MARKERS, context);
        emailPrivacy.anonymizeAuthors(userId);
        notificationPrivacy.anonymizeRuleAuthors(userId);
        runProductCleanup(Action.AFFINITY_AUTHORS, context);
    }
}
