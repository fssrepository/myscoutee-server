package com.raxim.myscoutee.domain.chat.dto;

import java.util.List;
import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.UserChatCountersDto;
import com.raxim.myscoutee.common.dto.SharedDtos.SubEventItemDto;
import com.raxim.myscoutee.domain.chat.dto.ConversationDtos.ChatMemberDto;
import com.raxim.myscoutee.domain.chat.dto.ConversationDtos.ChatSupportCaseDto;

public final class ChatDtos {
    private ChatDtos() {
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
            ChatNavigationContextDto navigationContext, String caseOfferId) implements ConversationDtos.OwnedChat {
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

    public record ChatPageResponseDto(
            List<ChatDto> items,
            Integer total,
            String nextCursor,
            Integer chats,
            UserChatCountersDto chatCounters) {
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

    public record ChatSupportCaseMutationRequestDto(
            String userId,
            String action) {
    }
}
