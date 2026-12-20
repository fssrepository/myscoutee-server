package com.raxim.myscoutee.domain.chat.service;
import java.util.*;
import org.springframework.util.StringUtils;
import com.raxim.myscoutee.domain.chat.document.Chat;
import com.raxim.myscoutee.domain.chat.document.ChatMessage;
import com.raxim.myscoutee.domain.chat.document.ChatMessage.ChatAvatarRecord;
import com.raxim.myscoutee.domain.chat.repository.ChatsRepository;
import com.raxim.myscoutee.domain.chat.repository.ChatMessagesRepository;
import com.raxim.myscoutee.domain.chat.api.ChatReview;
import com.raxim.myscoutee.domain.administration.dto.AdminDtos.AdminChatMessageDto;
@org.springframework.stereotype.Service
public class ChatReviewService implements ChatReview {
    private final ChatsRepository chatsRepository;
    private final ChatMessagesRepository chatMessagesRepository;
    public ChatReviewService(ChatsRepository chats, ChatMessagesRepository messages) { chatsRepository = chats; chatMessagesRepository = messages; }
    public ReportedChat reported(String requestedChatId, String requestedMessageId, String requestedReporterId, String requestedTargetId) {
        String chatId = normalize(requestedChatId);
        String messageId = normalize(requestedMessageId);
        String reporterUserId = normalize(requestedReporterId);
        String targetUserId = normalize(requestedTargetId);
        if (!StringUtils.hasText(chatId)
                || !StringUtils.hasText(messageId)
                || !StringUtils.hasText(reporterUserId)
                || !StringUtils.hasText(targetUserId)) {
            return null;
        }
        return chatsRepository.findByOwnerUserIdAndChatId(reporterUserId, chatId)
                .filter(chat -> chatIncludesMember(chat, targetUserId))
                .flatMap(chat -> chatMessagesRepository.findByChatIdAndMessageId(chat.getChatId(), messageId)
                        .filter(message -> messageId.equals(normalize(message.getId()))
                                && message.getSenderAvatar() != null
                                && targetUserId.equals(normalize(message.getSenderAvatar().getId())))
                        .map(message -> new ReportedChat(chat.getTitle(), List.of(toChatMessage(message)))))
                .orElse(null);
    }

    private boolean chatIncludesMember(Chat chat, String userId) {
        String normalizedUserId = normalize(userId);
        if (chat == null || !StringUtils.hasText(normalizedUserId)) {
            return false;
        }
        return chat.getMemberIds().stream()
                .map(this::normalize)
                .anyMatch(normalizedUserId::equals);
    }

    private AdminChatMessageDto toChatMessage(ChatMessage message) {
        ChatAvatarRecord avatar = message.getSenderAvatar();
        return new AdminChatMessageDto(
                message.getId(),
                message.getSender(),
                avatar == null ? null : avatar.getId(),
                avatar == null ? null : avatar.getInitials(),
                avatar == null ? null : avatar.getGender(),
                message.getText(),
                message.getTime(),
                message.getSentAtIso());
    }

    private String normalize(String value) { return value == null ? "" : value.trim(); }
    private List<ChatAccessRestriction> accessRestrictions = List.of();

    @org.springframework.beans.factory.annotation.Autowired(required = false)
    void setAccessRestrictions(List<ChatAccessRestriction> restrictions) {
        this.accessRestrictions = List.copyOf(restrictions);
    }

    @Override
    public ReportEvidence reportEvidence(String reporter, String target, String chatId, String messageId) {
        String actor = normalize(reporter);
        String sender = normalize(target);
        String conversation = normalize(chatId);
        String messageKey = normalize(messageId);
        if (actor.isEmpty() || sender.isEmpty() || conversation.isEmpty() || messageKey.isEmpty()) return null;

        var chat = chatsRepository.findByOwnerUserIdAndChatId(actor, conversation).orElse(null);
        if (!chatIncludesMember(chat, sender)) return null;
        // A stored chat copy can outlive an offer or case participation.
        for (var restriction : accessRestrictions) {
            if (!restriction.allows(chat, actor)) return null;
        }
        var message = chatMessagesRepository.findByChatIdAndMessageId(conversation, messageKey).orElse(null);
        if (message == null || message.getSenderAvatar() == null
                || !sender.equals(normalize(message.getSenderAvatar().getId()))) return null;
        return new ReportEvidence(chat.getChatId(), message.getId(), message.getText());
    }
}
