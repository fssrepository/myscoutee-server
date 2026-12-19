package com.raxim.myscoutee.domain.notifications.service;

import com.raxim.myscoutee.domain.accounts.api.AccountNotifications;
import com.raxim.myscoutee.domain.notifications.api.NotificationInbox;
import com.raxim.myscoutee.domain.notifications.mapper.UserNotificationMapper;
import com.raxim.myscoutee.domain.notifications.repository.UserNotificationPageRepository;
import com.raxim.myscoutee.domain.notifications.repository.UserNotificationsRepository;
import com.raxim.myscoutee.domain.notifications.document.UserNotification;
import java.time.Instant;
import org.springframework.util.StringUtils;

import org.springframework.stereotype.Service;

@Service
public class UserNotificationService extends UserNotificationInbox implements NotificationInbox {
    private static final String EVENT_INVITE_KIND = "event-invite";
    private static final String EVENT_SOURCE_TYPE = "event";

    public UserNotificationService(
            UserNotificationsRepository userNotificationsRepository,
            UserNotificationPageRepository userNotificationPageRepository,
            AccountNotifications accounts,
            UserNotificationMapper userNotificationMapper) {
        super(userNotificationsRepository, userNotificationPageRepository, accounts, userNotificationMapper);
    }

    @Override
    protected Integer communityActivityDelta(UserNotification notification, boolean markedRead) {
        return markedRead && "community".equals(notification.getSourceType())
                && "members".equals(notification.getPayload().get("communityAttention")) ? -1 : 0;
    }

    @Override
    public int markEventInvitationResolved(String recipientUserId, String eventId) {
        String normalizedRecipientUserId = notificationAccountId(recipientUserId);
        String normalizedEventId = safeText(eventId);
        if (!StringUtils.hasText(normalizedRecipientUserId)
                || !StringUtils.hasText(normalizedEventId)) {
            return 0;
        }
        long changed = userNotificationPageRepository.markUnreadBySource(
                normalizedRecipientUserId,
                EVENT_INVITE_KIND,
                EVENT_SOURCE_TYPE,
                normalizedEventId,
                Instant.now().toString());
        int changedCount = safeInt(changed);
        if (changedCount > 0) {
            accounts.incrementUnreadCounter(
                    normalizedRecipientUserId,
                    -changedCount);
        }
        return changedCount;
    }
}
