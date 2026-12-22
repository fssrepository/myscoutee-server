package com.raxim.myscoutee.domain.notifications.service;

import static org.assertj.core.api.Assertions.assertThat;
import static org.mockito.ArgumentMatchers.any;
import static org.mockito.ArgumentMatchers.eq;
import static org.mockito.Mockito.verify;
import static org.mockito.Mockito.when;

import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.extension.ExtendWith;
import org.mockito.Mock;
import org.mockito.junit.jupiter.MockitoExtension;

import com.raxim.myscoutee.domain.notifications.repository.UserNotificationPageRepository;
import com.raxim.myscoutee.domain.notifications.repository.UserNotificationsRepository;
import com.raxim.myscoutee.domain.accounts.api.AccountNotifications;
import com.raxim.myscoutee.domain.notifications.mapper.UserNotificationMapper;

@ExtendWith(MockitoExtension.class)
@org.junit.jupiter.api.Tag("standard")
class BackendUserNotificationServiceTest {
    @Mock
    private UserNotificationsRepository userNotificationsRepository;
    @Mock
    private UserNotificationPageRepository userNotificationPageRepository;
    @Mock
    private AccountNotifications accounts;
    @Mock
    private UserNotificationMapper userNotificationMapper;

    private UserNotificationService service;

    @BeforeEach
    void setUp() {
        service = new UserNotificationService(
                userNotificationsRepository,
                userNotificationPageRepository,
                accounts,
                userNotificationMapper);
    }

    @Test
    void resolvingAnEventInvitationReadsEveryUnreadNotificationForThatEvent() {
        when(accounts.notificationAccountId("viewer-1")).thenReturn("viewer-1");
        when(userNotificationPageRepository.markUnreadBySource(
                eq("viewer-1"),
                eq("event-invite"),
                eq("event"),
                eq("event-1"),
                any(String.class))).thenReturn(2L);

        int changed = service.markEventInvitationResolved(" viewer-1 ", " event-1 ");

        assertThat(changed).isEqualTo(2);
        verify(accounts).incrementUnreadCounter("viewer-1", -2);
    }
}
