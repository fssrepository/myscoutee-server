package com.raxim.myscoutee.domain.chat.repository;

import java.util.List;
import com.raxim.myscoutee.domain.chat.document.Chat;

public interface ChatsRepository extends SharedChatsRepository {
    List<Chat> findByEventId(String eventId);
}
