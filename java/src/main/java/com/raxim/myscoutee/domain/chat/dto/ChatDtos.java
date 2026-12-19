package com.raxim.myscoutee.domain.chat.dto;

import java.util.List;
import com.raxim.myscoutee.domain.chat.dto.ChatMessageDtos.ChatMessageAttachmentDto;
import com.raxim.myscoutee.domain.chat.dto.ChatMessageDtos.ChatMessageDto;
import com.raxim.myscoutee.domain.chat.dto.ChatMessageDtos.ChatMessageReplyDto;
import com.raxim.myscoutee.domain.chat.dto.ChatMessageDtos.ChatReadReceiptDto;

import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.UserChatCountersDto;
import com.raxim.myscoutee.common.dto.SharedDtos.SubEventItemDto;

public final class ChatDtos {
    private ChatDtos() {
    }

    public record ChatMemberDto(
            String id,
            String name,
            String initials,
            String gender,
            String imageUrl,
            String status) {
    }

    public record ChatDto(
            String id,
            String avatar,
            String title,
            String lastMessage,
            String lastSenderId,
            List<String> memberIds,
            List<ChatMemberDto> members,
            Integer unread,
            String dateIso,
            String contextStartAtIso,
            String contextEndAtIso,
            String channelType,
            String ownerId,
            Double distanceKm,
            Integer distanceMetersExact,
            ChatMetricsDto metrics,
            ChatSupportCaseDto supportCase,
            String eventId,
            String subEventId,
            String groupId,
            String ownerStatus,
            Long revision,
            ChatNavigationContextDto navigationContext, String caseOfferId) {
    }

    public record ChatHeaderSyncResponseDto(
            Long revision,
            boolean changed,
            String ownerStatus,
            Integer unread,
            String lastMessage,
            String lastSenderId,
            String dateIso,
            String contextStartAtIso,
            String contextEndAtIso,
            Integer chats,
            UserChatCountersDto chatCounters) {
    }

    public record ChatNavigationContextDto(
            String eventId,
            String eventTitle,
            String eventTarget,
            Integer eventPendingMembers,
            SubEventItemDto subEvent,
            ChatGroupContextDto group) {
    }

    public record ChatGroupContextDto(
            String id,
            String name,
            String source,
            Integer accepted,
            Integer pending,
            Integer capacityMin,
            Integer capacityMax) {
    }

    public record ChatMetricBucketDto(
            Integer accepted,
            Integer pending,
            Integer capacityMin,
            Integer capacityMax) {
    }

    public record ChatMetricsDto(
            ChatMetricBucketDto members,
            ChatMetricBucketDto transport,
            ChatMetricBucketDto accommodation,
            ChatMetricBucketDto supplies,
            Integer groupsCount,
            Integer pendingTotal) {
    }

    public record ChatSupportCaseDto(
            String status,
            ChatSupportCaseAssigneeDto assignee,
            String updatedAtIso) {
    }

    public record ChatSupportCaseAssigneeDto(
            String userId,
            String name,
            String initials) {
    }

    public record ChatPageResponseDto(
            List<ChatDto> items,
            Integer total,
            String nextCursor,
            Integer chats,
            UserChatCountersDto chatCounters) {
    }

    public record ChatMembersPageResponseDto(
            List<ChatMemberDto> items,
            Integer total,
            String nextCursor) {
    }

    public record ChatMessagesPageResponseDto(
            List<ChatMessageDto> items,
            Integer total,
            String nextCursor,
            ChatReadReceiptDto read,
            Integer notificationUnread) {
    }

    public record ChatPostMessageRequestDto(
            String text,
            ChatMessageReplyDto replyTo,
            List<ChatMessageAttachmentDto> attachments) {
    }

    public record ChatServiceEnsureRequestDto(
            String serviceContext,
            String eventId,
            String subEventId,
            String assetId,
            String targetUserId,
            String title,
            String lastMessage,
            String campaignId,
            String caseId,
            String announcementId, String caseOfferId) {
        public ChatServiceEnsureRequestDto(String serviceContext, String eventId, String subEventId,
                String assetId, String targetUserId, String title, String lastMessage) {
            this(serviceContext, eventId, subEventId, assetId, targetUserId, title, lastMessage, null, null, null, null);
        }
        public ChatServiceEnsureRequestDto(String serviceContext, String eventId, String subEventId,
                String assetId, String targetUserId, String title, String lastMessage, String campaignId, String caseId) {
            this(serviceContext, eventId, subEventId, assetId, targetUserId, title, lastMessage, campaignId, caseId, null, null);
        }
    }

    public record ChatMessageMutationRequestDto(
            String text,
            Boolean pinned,
            String emoji,
            List<ChatMessageAttachmentDto> attachments) {
    }

    public record ChatDeviceUpsertRequestDto(
            String userId,
            String deviceId,
            String platform,
            String firebaseToken,
            String huaweiToken,
            Boolean notificationsEnabled) {
    }

    public record ChatDeviceDeleteRequestDto(
            String userId,
            String deviceId,
            String firebaseToken,
            String huaweiToken) {
    }

    public record ChatSupportCaseMutationRequestDto(
            String userId,
            String action) {
    }
}
