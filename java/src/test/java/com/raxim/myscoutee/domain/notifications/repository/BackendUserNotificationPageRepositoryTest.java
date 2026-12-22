package com.raxim.myscoutee.domain.notifications.repository;

import static org.assertj.core.api.Assertions.assertThat;
import static org.mockito.ArgumentMatchers.any;
import static org.mockito.ArgumentMatchers.eq;
import static org.mockito.Mockito.verify;
import static org.mockito.Mockito.when;
import static org.mockito.Mockito.never;
import static org.assertj.core.api.Assertions.assertThatThrownBy;

import java.util.List;

import org.bson.Document;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.extension.ExtendWith;
import org.mockito.ArgumentCaptor;
import org.mockito.Mock;
import org.mockito.junit.jupiter.MockitoExtension;
import org.springframework.data.mongodb.core.FindAndModifyOptions;
import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.data.mongodb.core.query.Query;
import org.springframework.data.mongodb.core.query.Update;

import com.raxim.myscoutee.domain.notifications.document.UserNotification;

@ExtendWith(MockitoExtension.class)
@org.junit.jupiter.api.Tag("standard")
class BackendUserNotificationPageRepositoryTest {
    @Mock
    private MongoTemplate mongoTemplate;

    private UserNotificationPageRepository repository;

    @BeforeEach
    void setUp() {
        repository = new UserNotificationPageRepository(mongoTemplate,
                List.of(new com.raxim.myscoutee.domain.events.service.MemberAttentionService(mongoTemplate)));
    }

    @Test
    void communityDeliveryRetryDoesNotIncrementTwiceOrRecountNotifications() {
        UserNotification notification = notification("community-change", "2026-09-26T17:00:00Z");
        notification.setSourceType("community"); notification.setSourceId("group");
        notification.setPayload(java.util.Map.of("communityAttention", "members"));
        when(mongoTemplate.insert(notification)).thenReturn(notification)
                .thenThrow(new org.springframework.dao.DuplicateKeyException("already delivered"));
        assertThat(repository.insertIfAbsent(notification)).isTrue();
        assertThat(repository.insertIfAbsent(notification)).isFalse();
        var query = ArgumentCaptor.forClass(Query.class);
        var update = ArgumentCaptor.forClass(Update.class);
        verify(mongoTemplate).updateFirst(query.capture(), update.capture(), eq("activityMembers"));
        assertThat(query.getValue().getQueryObject().getString("ownerId")).isEqualTo("group");
        assertThat(update.getValue().getUpdateObject().get("$inc", Document.class).getInteger("communityUpdates")).isEqualTo(1);
        verify(mongoTemplate, org.mockito.Mockito.never()).count(any(Query.class), eq(UserNotification.class));
    }

    @Test
    void inboxStartsWithoutCommunityAndStillInsertsReadsAndListsItsNotifications() {
        try (var context = new org.springframework.context.annotation.AnnotationConfigApplicationContext()) {
            context.registerBean(MongoTemplate.class, () -> mongoTemplate);
            context.register(UserNotificationPageRepository.class);
            context.refresh();
            var inbox = context.getBean(UserNotificationPageRepository.class);
            UserNotification item = notification("existing-community-item", "2026-10-11T10:00:00Z");
            item.setSourceType("community");
            item.setPayload(java.util.Map.of("communityAttention", "members"));
            when(mongoTemplate.insert(item)).thenReturn(item);
            when(mongoTemplate.count(any(Query.class), eq(UserNotification.class))).thenReturn(1L);
            when(mongoTemplate.find(any(Query.class), eq(UserNotification.class))).thenReturn(List.of(item));
            when(mongoTemplate.findAndModify(any(Query.class), any(Update.class),
                    any(FindAndModifyOptions.class), eq(UserNotification.class))).thenReturn(item);

            assertThat(inbox.insertIfAbsent(item)).isTrue();
            assertThat(inbox.findPage("viewer-1", false, 20, null).records()).containsExactly(item);
            assertThat(inbox.markRead(item.getId(), "viewer-1", "2026-10-11T11:00:00Z")).contains(item);
            verify(mongoTemplate, never()).updateFirst(any(Query.class), any(Update.class), eq("activityMembers"));
        }
    }

    @Test
    void communityFirstReadDecrementsTheExistingCounterOnceWithItsLowerBound() {
        UserNotification item = notification("community-change", "2026-10-11T10:00:00Z");
        item.setSourceType("community"); item.setSourceId("group");
        item.setPayload(java.util.Map.of("communityAttention", "members"));
        when(mongoTemplate.findAndModify(any(Query.class), any(Update.class),
                any(FindAndModifyOptions.class), eq(UserNotification.class))).thenReturn(item, null);

        assertThat(repository.markRead(item.getId(), "viewer-1", "2026-10-11T11:00:00Z")).contains(item);
        assertThat(repository.markRead(item.getId(), "viewer-1", "2026-10-11T11:00:00Z")).isEmpty();

        var query = ArgumentCaptor.forClass(Query.class);
        var update = ArgumentCaptor.forClass(Update.class);
        verify(mongoTemplate).updateFirst(query.capture(), update.capture(), eq("activityMembers"));
        assertThat(query.getValue().getQueryObject()).containsEntry("ownerType", "community")
                .containsEntry("ownerId", "group").containsEntry("userId", "viewer-1")
                .containsEntry("communityUpdates", new Document("$gte", 1));
        assertThat(update.getValue().getUpdateObject().get("$inc", Document.class))
                .containsEntry("communityUpdates", -1);
    }

    @Test
    void ordinaryNotificationAndOtherCommunityAttentionDoNotTouchMemberships() {
        for (String type : List.of("chat", "community")) {
            UserNotification item = notification(type, "2026-10-11T10:00:00Z");
            item.setSourceType(type);
            item.setPayload(java.util.Map.of("communityAttention", "other"));
            assertThat(repository.insertIfAbsent(item)).isTrue();
        }
        verify(mongoTemplate, never()).updateFirst(any(Query.class), any(Update.class), eq("activityMembers"));
    }

    @Test
    void configuredOwnerFailureStillPropagatesToTheDeliveryWorker() {
        UserNotification item = notification("community-change", "2026-10-11T10:00:00Z");
        item.setSourceType("community"); item.setSourceId("group");
        item.setPayload(java.util.Map.of("communityAttention", "members"));
        when(mongoTemplate.updateFirst(any(Query.class), any(Update.class), eq("activityMembers")))
                .thenThrow(new IllegalStateException("owner unavailable"));
        assertThatThrownBy(() -> repository.insertIfAbsent(item))
                .isInstanceOf(IllegalStateException.class).hasMessage("owner unavailable");
    }

    private UserNotification notification(String id, String createdDate) {
        UserNotification notification = new UserNotification();
        notification.setId(id);
        notification.setRecipientUserId("viewer-1");
        notification.setCreatedDate(createdDate);
        return notification;
    }
}
