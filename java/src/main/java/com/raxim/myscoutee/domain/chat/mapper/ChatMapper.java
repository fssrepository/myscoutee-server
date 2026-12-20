package com.raxim.myscoutee.domain.chat.mapper;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import org.springframework.stereotype.Component;
import org.springframework.util.StringUtils;
import com.raxim.myscoutee.domain.chat.document.Chat;
import com.raxim.myscoutee.domain.accounts.api.ProfileSummary;
import com.raxim.myscoutee.domain.chat.dto.ChatDtos.ChatDto;
import com.raxim.myscoutee.domain.chat.dto.ConversationDtos.ChatMemberDto;
import com.raxim.myscoutee.domain.chat.dto.ChatDtos.ChatMetricsDto;
import com.raxim.myscoutee.domain.chat.dto.ChatDtos.ChatNavigationContextDto;

@Component
public class ChatMapper extends ChatParticipantMapper<ChatDto> {
    public ChatDto toDto(Chat record) {
        return toDto(record, Map.of());
    }

    @Override
    public ChatDto toDto(Chat record, Map<String, ProfileSummary> usersById) {
        if (record == null) {
            return null;
        }
        List<String> memberIds = new ArrayList<>(record.getMemberIds() == null ? List.of() : record.getMemberIds());
        return new ChatDto(
                normalizeId(record.getChatId()),
                safeText(record.getAvatar()),
                safeText(record.getTitle()),
                safeText(record.getLastMessage()),
                safeText(record.getLastSenderId()),
                memberIds,
                toMemberDtos(memberIds, usersById),
                normalizeCount(record.getUnread()),
                record.getDateIso(),
                record.getContextStartAtIso(),
                record.getContextEndAtIso(),
                record.getChannelType(),
                record.getOwnerId(),
                record.getDistanceKm(),
                record.getDistanceMetersExact(),
                null,
                toSupportCaseDto(record),
                normalizeId(record.getEventId()),
                normalizeId(record.getSubEventId()),
                normalizeId(record.getGroupId()),
                StringUtils.hasText(safeText(record.getOwnerStatus())) ? safeText(record.getOwnerStatus()) : null,
                normalizeRevision(record.getRevision()),
                null, record.getCaseOfferId());
    }

    public ChatDto withMetrics(ChatDto dto, ChatMetricsDto metrics) {
        if (dto == null || Objects.equals(dto.metrics(), metrics)) {
            return dto;
        }
        return new ChatDto(
                dto.id(),
                dto.avatar(),
                dto.title(),
                dto.lastMessage(),
                dto.lastSenderId(),
                new ArrayList<>(dto.memberIds() == null ? List.of() : dto.memberIds()),
                new ArrayList<>(dto.members() == null ? List.of() : dto.members()),
                dto.unread(),
                dto.dateIso(),
                dto.contextStartAtIso(),
                dto.contextEndAtIso(),
                dto.channelType(),
                dto.ownerId(),
                dto.distanceKm(),
                dto.distanceMetersExact(),
                metrics,
                dto.supportCase(),
                dto.eventId(),
                dto.subEventId(),
                dto.groupId(),
                dto.ownerStatus(),
                dto.revision(),
                dto.navigationContext(), dto.caseOfferId());
    }

    public ChatDto withMembers(ChatDto dto, List<String> memberIds, Map<String, ProfileSummary> usersById) {
        if (dto == null) {
            return null;
        }
        List<String> normalizedMemberIds = new ArrayList<>(memberIds == null ? List.of() : memberIds);
        List<ChatMemberDto> members = toMemberDtos(normalizedMemberIds, usersById);
        if (Objects.equals(dto.memberIds(), normalizedMemberIds) && Objects.equals(dto.members(), members)) {
            return dto;
        }
        return new ChatDto(
                dto.id(),
                dto.avatar(),
                dto.title(),
                dto.lastMessage(),
                dto.lastSenderId(),
                normalizedMemberIds,
                members,
                dto.unread(),
                dto.dateIso(),
                dto.contextStartAtIso(),
                dto.contextEndAtIso(),
                dto.channelType(),
                dto.ownerId(),
                dto.distanceKm(),
                dto.distanceMetersExact(),
                dto.metrics(),
                dto.supportCase(),
                dto.eventId(),
                dto.subEventId(),
                dto.groupId(),
                dto.ownerStatus(),
                dto.revision(),
                dto.navigationContext(), dto.caseOfferId());
    }

    public ChatDto withNavigationContext(ChatDto dto, ChatNavigationContextDto navigationContext) {
        if (dto == null || Objects.equals(dto.navigationContext(), navigationContext)) {
            return dto;
        }
        return new ChatDto(
                dto.id(),
                dto.avatar(),
                dto.title(),
                dto.lastMessage(),
                dto.lastSenderId(),
                new ArrayList<>(dto.memberIds() == null ? List.of() : dto.memberIds()),
                new ArrayList<>(dto.members() == null ? List.of() : dto.members()),
                dto.unread(),
                dto.dateIso(),
                dto.contextStartAtIso(),
                dto.contextEndAtIso(),
                dto.channelType(),
                dto.ownerId(),
                dto.distanceKm(),
                dto.distanceMetersExact(),
                dto.metrics(),
                dto.supportCase(),
                dto.eventId(),
                dto.subEventId(),
                dto.groupId(),
                dto.ownerStatus(),
                dto.revision(),
                navigationContext, dto.caseOfferId());
    }

}
