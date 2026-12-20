package com.raxim.myscoutee.domain.chat.mapper;

import org.springframework.stereotype.Component;

import com.raxim.myscoutee.domain.chat.api.SystemChatMessages;

@Component
public final class RoomMessageText implements ChatMessageMapper.SystemText {
    @Override
    public String forMessage(String messageId) {
        return SystemChatMessages.RANDOM_ROOM_WELCOME_MESSAGE_ID.equals(messageId)
                ? SystemChatMessages.RANDOM_ROOM_WELCOME_MESSAGE : null;
    }
}
