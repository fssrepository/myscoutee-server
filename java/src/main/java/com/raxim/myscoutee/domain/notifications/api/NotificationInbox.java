package com.raxim.myscoutee.domain.notifications.api;

import java.util.List;
import com.raxim.myscoutee.domain.notifications.dto.NotificationDtos.*;

public interface NotificationInbox extends ChatNotifications, EventInvitationNotifications {
    UserNotificationsPageResponseDto queryPage(
            String recipientUserId,
            String requestedBucket,
            Integer requestedLimit,
            String cursor);
    UserNotificationsPageResponseDto queryPage(String recipientUserId, String requestedBucket, Integer requestedLimit, String cursor, String workspace);
    UserNotificationReadResponseDto markRead(String recipientUserId, String notificationId);
    UserNotificationsSyncResponseDto sync(
            String recipientUserId,
            UserNotificationsSyncRequestDto request);
    int markEventInvitationResolved(String recipientUserId, String eventId);
    UserNotificationPreferenceDto updateMutedPreference(String recipientUserId, Boolean muted);
}
