package com.raxim.myscoutee.domain.notifications.service;

import static org.assertj.core.api.Assertions.assertThat;
import static org.mockito.ArgumentMatchers.any;
import static org.mockito.Mockito.never;
import static org.mockito.Mockito.verify;
import static org.mockito.Mockito.when;

import java.util.List;
import java.util.Map;
import java.util.Optional;

import org.junit.jupiter.api.Test;
import org.mockito.ArgumentCaptor;

import com.raxim.myscoutee.domain.notifications.document.NotificationOutboxItem;
import com.raxim.myscoutee.domain.notifications.repository.NotificationOutboxRepository;
import com.raxim.myscoutee.domain.notifications.api.NotificationDelivery.NotificationIntent;

@org.junit.jupiter.api.Tag("standard")
class BackendNotificationOutboxServiceTest {
    @Test
    void startsWithoutGroupOwnerAndRetainsRecipientAccountAndWorkspacePayload() {
        var repository = org.mockito.Mockito.mock(NotificationOutboxRepository.class);
        when(repository.save(any(NotificationOutboxItem.class))).thenAnswer(call -> call.getArgument(0));
        var accounts = org.mockito.Mockito.mock(com.raxim.myscoutee.domain.accounts.api.AccountNotifications.class);
        when(accounts.recipients(List.of("profile"))).thenReturn(List.of(
                new com.raxim.myscoutee.domain.accounts.api.AccountNotifications.Recipient(
                        "profile", "account", "workspace", true, List.of())));
        var scopes = org.mockito.Mockito.mock(com.raxim.myscoutee.domain.platform.api.JobAudience.class);
        when(scopes.usersByGroup(List.of("profile"))).thenReturn(Map.of("workspace", List.of("profile")));
        try (var context = new org.springframework.context.annotation.AnnotationConfigApplicationContext()) {
            context.registerBean(NotificationOutboxRepository.class, () -> repository);
            context.registerBean(com.raxim.myscoutee.domain.accounts.api.AccountNotifications.class, () -> accounts);
            context.registerBean(com.raxim.myscoutee.domain.platform.api.JobAudience.class, () -> scopes);
            context.registerBean(com.raxim.myscoutee.domain.platform.api.NotificationPolicy.class,
                    () -> org.mockito.Mockito.mock(com.raxim.myscoutee.domain.platform.api.NotificationPolicy.class));
            context.registerBean(com.raxim.myscoutee.domain.platform.api.AuthenticationMode.class,
                    () -> org.mockito.Mockito.mock(com.raxim.myscoutee.domain.platform.api.AuthenticationMode.class));
            context.registerBean(com.raxim.myscoutee.domain.chat.api.ChatPresence.class,
                    () -> org.mockito.Mockito.mock(com.raxim.myscoutee.domain.chat.api.ChatPresence.class));
            context.registerBean(com.raxim.myscoutee.common.redis.RedisStreamRetentionService.class,
                    () -> org.mockito.Mockito.mock(com.raxim.myscoutee.common.redis.RedisStreamRetentionService.class));
            context.registerBean(org.springframework.data.mongodb.core.MongoTemplate.class,
                    () -> org.mockito.Mockito.mock(org.springframework.data.mongodb.core.MongoTemplate.class));
            context.registerBean(com.raxim.myscoutee.common.config.mongo.MongoChangeStreamService.class,
                    () -> org.mockito.Mockito.mock(com.raxim.myscoutee.common.config.mongo.MongoChangeStreamService.class));
            context.registerBean(com.raxim.myscoutee.common.config.mongo.ScheduledMongoSessionRunner.class,
                    () -> org.mockito.Mockito.mock(com.raxim.myscoutee.common.config.mongo.ScheduledMongoSessionRunner.class));
            context.registerBean(com.raxim.myscoutee.domain.administration.api.OperationalTelemetry.class,
                    () -> org.mockito.Mockito.mock(com.raxim.myscoutee.domain.administration.api.OperationalTelemetry.class));
            context.registerBean(com.raxim.myscoutee.domain.notifications.api.NotificationJobs.class,
                    () -> org.mockito.Mockito.mock(com.raxim.myscoutee.domain.notifications.api.NotificationJobs.class));
            context.registerBean(com.raxim.myscoutee.common.delivery.OutboundRetryWorker.class,
                    () -> org.mockito.Mockito.mock(com.raxim.myscoutee.common.delivery.OutboundRetryWorker.class));
            context.register(NotificationOutboxService.class);
            context.refresh();
            var item = context.getBean(NotificationOutboxService.class)
                    .enqueue(intent(List.of("profile"), Map.of())).orElseThrow();
            assertThat(item.getRecipientUserIds()).containsExactly("account");
            assertThat(item.getPayload()).containsEntry("workspaceGroupId", "workspace")
                    .doesNotContainKey("workspaceGroupName");
            assertThat(item.getPayload().get("url")).contains("workspaceGroupId=workspace");
        }
        verify(accounts).recipients(List.of("profile"));
    }

    @Test
    void workspaceLabelKeepsOneExistingOwnerReadAndPropagatesFailure() {
        var repository = org.mockito.Mockito.mock(NotificationOutboxRepository.class);
        when(repository.save(any(NotificationOutboxItem.class))).thenAnswer(call -> call.getArgument(0));
        var service = new NotificationOutboxService(repository);
        var accounts = org.mockito.Mockito.mock(com.raxim.myscoutee.domain.accounts.api.AccountNotifications.class);
        when(accounts.recipients(List.of("profile"))).thenReturn(List.of(
                new com.raxim.myscoutee.domain.accounts.api.AccountNotifications.Recipient(
                        "profile", "account", "workspace", true, List.of())));
        var scopes = org.mockito.Mockito.mock(com.raxim.myscoutee.domain.platform.api.JobAudience.class);
        when(scopes.usersByGroup(List.of("profile"))).thenReturn(Map.of("workspace", List.of("profile")));
        var groups = org.mockito.Mockito.mock(com.raxim.myscoutee.domain.groups.api.GroupDirectory.class,
                org.mockito.Answers.CALLS_REAL_METHODS);
        when(groups.name("workspace")).thenReturn(Optional.of(
                new com.raxim.myscoutee.domain.groups.api.GroupDirectory.GroupName("Workspace name")));
        org.springframework.test.util.ReflectionTestUtils.setField(service, "jobGroupScope", scopes);
        org.springframework.test.util.ReflectionTestUtils.setField(service, "accounts", accounts);
        org.springframework.test.util.ReflectionTestUtils.setField(service, "workspaceNames", groups);
        assertThat(service.enqueue(intent(List.of("profile"), Map.of())).orElseThrow().getPayload())
                .containsEntry("workspaceGroupName", "Workspace name");
        verify(groups).name("workspace");
        when(groups.name("workspace")).thenThrow(new IllegalStateException("workspace owner unavailable"));
        org.mockito.Mockito.clearInvocations(repository);
        org.assertj.core.api.Assertions.assertThatThrownBy(() -> service.enqueue(intent(List.of("profile"), Map.of())))
                .hasMessage("workspace owner unavailable");
        verify(repository, never()).save(any());
    }

    @Test
    void mixedRecipientsCreateSeparateDurableItemsAndRestoreCallerScope() {
        var repository = org.mockito.Mockito.mock(NotificationOutboxRepository.class);
        when(repository.save(any(NotificationOutboxItem.class))).thenAnswer(invocation -> invocation.getArgument(0));
        var mongo = org.mockito.Mockito.mock(org.springframework.data.mongodb.core.MongoTemplate.class);
        var dating = new com.raxim.myscoutee.domain.accounts.document.Users(); dating.setUserId("dating");
        var work = new com.raxim.myscoutee.domain.accounts.document.Users(); work.setUserId("work"); work.setWorkspaceGroupId("myscoutee-work");
        when(mongo.find(any(org.springframework.data.mongodb.core.query.Query.class), org.mockito.ArgumentMatchers.eq(com.raxim.myscoutee.domain.accounts.document.Users.class))).thenReturn(List.of(dating, work));
        var service = new NotificationOutboxService(repository);
        org.springframework.test.util.ReflectionTestUtils.setField(service, "jobGroupScope", com.raxim.myscoutee.domain.groups.service.GroupTestSupport.jobScope(mongo));
        service.enqueue(intent(List.of("dating", "work"), Map.of()));
        var captured = org.mockito.ArgumentCaptor.forClass(NotificationOutboxItem.class);
        verify(repository, org.mockito.Mockito.times(2)).save(captured.capture());
        var items = captured.getAllValues();
        assertThat(items.get(0).getBaseGroupId()).isNull();
        assertThat(items.get(0).getRecipientUserIds()).containsExactly("dating");
        assertThat(items.get(1).getBaseGroupId()).isEqualTo("myscoutee-work");
        assertThat(items.get(1).getRecipientUserIds()).containsExactly("work");
        assertThat(items.get(0).getCollapseKey()).isNotEqualTo(items.get(1).getCollapseKey());
        assertThat(com.raxim.myscoutee.domain.platform.api.JobGroupContext.isActive()).isFalse();
    }

    private NotificationIntent intent(List<String> recipientUserIds, Map<String, String> payload) {
        return new NotificationIntent(
                "asset-review",
                "asset",
                "asset-1",
                "asset-active-managers",
                recipientUserIds,
                "Asset needs review",
                "Asset needs review.",
                "/game",
                "/asset.webp",
                "/badge.webp",
                "asset-review-asset-1",
                payload,
                "worker");
    }
}
