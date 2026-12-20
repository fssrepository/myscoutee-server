package com.raxim.myscoutee.domain.chat.service;

import static com.raxim.myscoutee.domain.chat.service.ChatRecordValues.*;
import static com.raxim.myscoutee.domain.chat.service.ChatRecordContext.*;
import com.raxim.myscoutee.domain.groups.api.WorkspaceContext;
import com.raxim.myscoutee.domain.accounts.api.ProfileReadState;
import com.raxim.myscoutee.domain.administration.api.AdministratorClassification;
import com.raxim.myscoutee.domain.administration.api.OperationalTelemetry;
import com.raxim.myscoutee.domain.chat.document.ContactChatAccess;
import java.time.Instant;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import org.bson.Document;
import org.springframework.http.HttpStatus;
import org.springframework.data.mongodb.core.BulkOperations;
import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.data.mongodb.core.aggregation.Aggregation;
import org.springframework.data.mongodb.core.aggregation.AggregationOperation;
import org.springframework.data.mongodb.core.aggregation.AggregationResults;
import org.springframework.data.mongodb.core.query.Criteria;
import org.springframework.data.mongodb.core.query.Query;
import org.springframework.data.mongodb.core.query.Update;
import org.springframework.dao.DuplicateKeyException;
import org.springframework.stereotype.Service;
import org.springframework.util.StringUtils;
import org.springframework.web.server.ResponseStatusException;
import com.raxim.myscoutee.domain.chat.document.Chat;
import com.raxim.myscoutee.domain.chat.document.ChatMessage;
import com.raxim.myscoutee.domain.accounts.api.ProfileSummary;
import com.raxim.myscoutee.domain.chat.dto.ChatDtos.ChatDto;
import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.UserChatCountersDto;
import com.raxim.myscoutee.domain.chat.dto.ChatMessageDtos.ChatMessageDto;
import com.raxim.myscoutee.domain.chat.dto.ConversationDtos.ChatMemberDto;
import com.raxim.myscoutee.domain.chat.dto.ConversationDtos.ChatMembersPageResponseDto;
import com.raxim.myscoutee.domain.chat.dto.ConversationDtos.ChatMessagesPageResponseDto;
import com.raxim.myscoutee.domain.chat.dto.ChatDtos.ChatPageResponseDto;
import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.UserMenuCountersDto;
import com.raxim.myscoutee.domain.chat.repository.ChatMessagesRepository;
import com.raxim.myscoutee.domain.chat.repository.ChatsRepository;
import com.raxim.myscoutee.domain.accounts.api.ProfileSummaries;
import com.raxim.myscoutee.domain.access.api.ResourcePermissions;
import com.raxim.myscoutee.domain.chat.mapper.ChatMapper;
import com.raxim.myscoutee.domain.chat.mapper.ChatMessageMapper;
import com.raxim.myscoutee.domain.notifications.api.NotificationInbox;

@Service
public class ChatService extends ChatOperations<ProfileSummaries, ResourcePermissions, UserChatCountersDto> implements com.raxim.myscoutee.domain.chat.api.ChatQueries<ChatDto, ChatPageResponseDto, ChatMessagesPageResponseDto>,
        com.raxim.myscoutee.domain.chat.api.ChatSocketActions {
    private ChatMemberPages memberPages;

    @org.springframework.beans.factory.annotation.Autowired(required = false)
    void setMemberPages(ChatMemberPages memberPages) {
        this.memberPages = memberPages;
    }
    private final ProfileReadState profilePresentation;
    private final AdministratorClassification adminMenuCounterService;
    private ChatPagePresentation pagePresentation;

    @org.springframework.beans.factory.annotation.Autowired(required = false)
    void setPagePresentation(ChatPagePresentation pagePresentation) {
        this.pagePresentation = pagePresentation;
    }
    private List<ChatAccessRestriction> accessRestrictions = List.of();

    @org.springframework.beans.factory.annotation.Autowired(required = false)
    void setAccessRestrictions(List<ChatAccessRestriction> accessRestrictions) {
        this.accessRestrictions = accessRestrictions;
    }
    private final ChatMapper chatMapper;
    public ChatService(
            ChatsRepository chatsRepository,
            ChatMessagesRepository chatMessagesRepository,
            MongoTemplate mongoTemplate,
            ProfileSummaries profileDirectory,
            ProfileReadState profilePresentation,
            ChatStreamPublisher chatStreamPublisher,
            ChatPushNotificationService chatPushNotificationService,
            NotificationInbox userNotificationService,
            OperationalTelemetry adminTelemetryService,
            AdministratorClassification adminMenuCounterService,
            ResourcePermissions accessControlService,
            ChatMapper chatMapper,
            ChatMessageMapper chatMessageMapper,
            com.raxim.myscoutee.domain.accounts.api.AccountDevices accountDevices,
            com.raxim.myscoutee.domain.accounts.api.ChatCounters chatCounters,
            com.raxim.myscoutee.domain.accounts.api.SelectedProfile selectedProfile) {
        super(chatsRepository, chatMessagesRepository, mongoTemplate, profileDirectory, accessControlService,
                chatMessageMapper, selectedProfile, chatStreamPublisher, chatPushNotificationService, adminTelemetryService,
                accountDevices, chatCounters, userNotificationService, profilePresentation);

        this.profilePresentation = profilePresentation;
        this.adminMenuCounterService = adminMenuCounterService;
        this.chatMapper = chatMapper;
    }

    public List<ChatDto> queryChats(String requestedUserId) {
        return queryChatPage(
                requestedUserId,
                "all",
                "date",
                "desc",
                null,
                null,
                MAX_CHAT_MESSAGES_PAGE_SIZE,
                null,
                null,
                false,
                null).items();
    }

    public ChatDto queryChatById(String chatId, String requestedUserId) {
        String userId = resolveChatActor(chatId, requireResolvedUserId(requestedUserId));
        ChatDocumentsSnapshot snapshot = requireChat(chatId, userId);
        Chat chat = snapshot.viewerChat() == null
                ? snapshot.chatDocuments().get(0)
                : snapshot.viewerChat();
        return toChatDto(chat, chatMemberUsers(List.of(chat)));
    }

    public ChatPageResponseDto queryChatPage(
            String requestedUserId,
            String contextFilterValue,
            String sortValue,
            String sortDirectionValue,
            String secondaryFilterValue,
            String cursor,
            Integer limitValue,
            String rangeStartIso,
            String rangeEndIso,
            Boolean adminServiceOnly,
            String supportCaseFilterValue) {
        String userId = resolveUserId(requestedUserId);
        if (!StringUtils.hasText(userId)) {
            return chatPageResponse(userId, List.of(), 0, null);
        }

        String contextFilter = normalizeChatContextFilter(contextFilterValue);
        String sort = normalizeChatQuerySort(sortValue, secondaryFilterValue);
        boolean sortAscending = resolveChatSortAscending(sort, sortDirectionValue);
        long rangeStartMs = parseIsoMillis(rangeStartIso, Long.MIN_VALUE);
        long rangeEndMs = parseIsoMillis(rangeEndIso, Long.MAX_VALUE);
        if (rangeStartMs > rangeEndMs) {
            return chatPageResponse(userId, List.of(), 0, null);
        }
        if (Boolean.TRUE.equals(adminServiceOnly) && "service".equals(contextFilter)) {
            return querySupportCasePage(
                    userId,
                    sort,
                    sortAscending,
                    cursor,
                    limitValue,
                    rangeStartMs,
                    rangeEndMs,
                    supportCaseFilterValue);
        }

        int limit = normalizeChatPageLimit(limitValue);
        int offset = parseChatCursorOffset(cursor);
        Criteria criteria = chatPageCriteria(
                userId,
                contextFilter,
                rangeStartIso,
                rangeEndIso,
                false,
                null);
        Query pageQuery = new Query(criteria)
                .with(chatPageSort(sort, sortAscending))
                .skip(offset)
                .limit(limit);
        var records = mongoTemplate.find(pageQuery, Chat.class);
        long total = records.size() < limit && (offset == 0 || !records.isEmpty())
                ? (long) offset + records.size() : mongoTemplate.count(new Query(criteria), Chat.class);
        List<ChatDto> items = chatDtosWithMetrics(records);
        int endOffset = offset + items.size();
        String nextCursor = endOffset < total && !items.isEmpty()
                ? Integer.toString(endOffset)
                : null;
        return chatPageResponse(userId, items, safePageTotal(total), nextCursor);
    }

    public ChatDto ensureContactChat(String requestedUserId, String targetUserId) {
        String actorId = accountUserId(requireResolvedUserId(requestedUserId));
        String targetId = normalizeId(targetUserId);
        Map<String, ProfileSummary> users = requireContactTargets(actorId, List.of(targetId), true);
        requireContactChatConsent(actorId, targetId);
        List<String> participantIds = new ArrayList<>(List.of(actorId, targetId));
        participantIds.sort(String::compareTo);
        String chatId = "c-contact-" + java.util.Base64.getUrlEncoder().withoutPadding().encodeToString(String.join("\n", participantIds).getBytes(StandardCharsets.UTF_8));
        // Only initialize missing owner copies: reopening must never replace messages or unread state.
        for (String ownerId : participantIds) {
            String otherId = ownerId.equals(actorId) ? targetId : actorId;
            ProfileSummary other = users.get(otherId);
            mongoTemplate.upsert(Query.query(Criteria.where("_id").is(buildMongoId(ownerId, chatId))), new Update()
                    .setOnInsert("chatId", chatId).setOnInsert("ownerUserId", ownerId)
                    .setOnInsert("channelType", "contact").setOnInsert("memberIds", participantIds)
                    .setOnInsert("title", safeText(other.getName())).setOnInsert("avatar", resolveUserInitials(other, otherId))
                    .setOnInsert("lastMessage", "").setOnInsert("lastSenderId", "")
                    .setOnInsert("unread", 0).setOnInsert("revision", 1L)
                    .setOnInsert("dateIso", Instant.now().toString()), Chat.class);
        }
        return queryChatById(chatId, actorId);
    }

    public ChatDto addContactChatMembers(String chatId, String requestedUserId, List<String> userIds) {
        String actorId = accountUserId(requireResolvedUserId(requestedUserId));
        ChatDocumentsSnapshot snapshot = requireChat(chatId, actorId);
        Chat chat = snapshot.viewerChat();
        if (chat == null || !"contact".equals(chat.getChannelType()))
            throw new ResponseStatusException(HttpStatus.FORBIDDEN, "Only contact chats accept contact invitations.");
        List<String> targets = (userIds == null ? List.<String>of() : userIds).stream()
                .map(ChatRecordValues::normalizeId).distinct().toList();
        if (targets.isEmpty()) return toChatDto(chat, chatMemberUsers(List.of(chat)));
        if (targets.size() > 100) throw new ResponseStatusException(HttpStatus.BAD_REQUEST, "Too many contacts.");
        List<String> newTargets = targets.stream().filter(id -> !safeMemberIds(chat.getMemberIds()).contains(id)).toList();
        if (!newTargets.isEmpty()) {
            requireContactTargets(actorId, newTargets);
            List<String> consentIds = newTargets.stream().map(target -> ContactChatAccess.pairId(actorId, target)).toList();
            long approved = mongoTemplate.count(Query.query(Criteria.where("_id").in(consentIds)
                    .and("status").is("approved")), ContactChatAccess.class);
            if (approved != consentIds.size())
                throw new ResponseStatusException(HttpStatus.FORBIDDEN, "Direct chat access requires approval.");
            mongoTemplate.updateMulti(Query.query(Criteria.where("chatId").is(snapshot.chatId())),
                    new Update().addToSet("memberIds").each(newTargets.toArray()).inc("revision", 1L), Chat.class);
        }
        List<Chat> copies = chatsRepository.findByChatId(snapshot.chatId());
        Set<String> participants = new LinkedHashSet<>();
        for (Chat copy : copies) participants.addAll(safeMemberIds(copy.getMemberIds()));
        for (String targetId : targets) {
            // A retry also finishes owner copies after an interrupted member update.
            mongoTemplate.upsert(Query.query(Criteria.where("_id").is(buildMongoId(targetId, snapshot.chatId()))), new Update()
                    .setOnInsert("chatId", snapshot.chatId()).setOnInsert("ownerUserId", targetId)
                    .setOnInsert("channelType", "contact").setOnInsert("memberIds", List.copyOf(participants))
                    .setOnInsert("title", chat.getTitle()).setOnInsert("avatar", chat.getAvatar())
                    .setOnInsert("lastMessage", chat.getLastMessage()).setOnInsert("lastSenderId", chat.getLastSenderId())
                    .setOnInsert("unread", 0).setOnInsert("revision", nextChatRevision(chat))
                    .setOnInsert("dateIso", chat.getDateIso()), Chat.class);
        }
        // Merge concurrent invitations after inserting copies without replacing any message/counter state.
        copies = chatsRepository.findByChatId(snapshot.chatId());
        for (Chat copy : copies) participants.addAll(safeMemberIds(copy.getMemberIds()));
        mongoTemplate.updateMulti(Query.query(Criteria.where("chatId").is(snapshot.chatId())),
                new Update().addToSet("memberIds").each(participants.toArray()), Chat.class);
        for (Chat copy : copies) copy.setMemberIds(List.copyOf(participants));
        evictChatOwnerReadCaches(copies);
        Chat result = findOwnerChat(copies, actorId);
        return toChatDto(result, chatMemberUsers(List.of(result)));
    }

    private Map<String, ProfileSummary> requireContactTargets(String actorId, List<String> targetIds) {
        return requireContactTargets(actorId, targetIds, false);
    }

    private Map<String, ProfileSummary> requireContactTargets(String actorId, List<String> targetIds, boolean allowApprovedPair) {
        if (targetIds.isEmpty() || targetIds.size() > 100 || targetIds.contains(actorId)
                || targetIds.stream().anyMatch(id -> !StringUtils.hasText(id)))
            throw new ResponseStatusException(HttpStatus.BAD_REQUEST, "Select another contact.");
        Set<String> allowed = new LinkedHashSet<>(profileDirectory.savedContactIds(actorId));
        for (String targetId : targetIds) if (allowApprovedPair && !allowed.contains(targetId)) {
            var consent = mongoTemplate.findById(ContactChatAccess.pairId(actorId, targetId),
                    ContactChatAccess.class);
            if (consent != null && "approved".equals(consent.status())) allowed.add(targetId);
        }
        if (!allowed.containsAll(targetIds))
            throw new ResponseStatusException(HttpStatus.NOT_FOUND, "Contact unavailable.");
        Set<String> participantIds = new LinkedHashSet<>(targetIds); participantIds.add(actorId);
        Map<String, ProfileSummary> users = new LinkedHashMap<>();
        for (ProfileSummary user : profileDirectory.findByUserIdIn(participantIds)) {
            if (!StringUtils.hasText(user.getDeletedAtIso()) && !"deleted".equalsIgnoreCase(user.getProfileStatus()))
                users.put(user.getUserId(), user);
        }
        ProfileSummary actor = users.get(actorId);
        if (targetIds.stream().anyMatch(id -> !WorkspaceContext.sameWorkspace(actor, users.get(id))))
            throw new ResponseStatusException(HttpStatus.NOT_FOUND, "Contact unavailable.");
        return users;
    }

    private ChatPageResponseDto querySupportCasePage(
            String userId,
            String sort,
            boolean sortAscending,
            String cursor,
            Integer limitValue,
            long rangeStartMs,
            long rangeEndMs,
            String supportCaseFilterValue) {
        ProfileSummary actor = findUser(userId);
        if (!isAdminUser(actor)) {
            throw new ResponseStatusException(HttpStatus.FORBIDDEN, "Admin access is required.");
        }
        int limit = normalizeChatPageLimit(limitValue);
        int offset = parseChatCursorOffset(cursor);
        String supportCaseFilter = normalizeSupportCaseFilter(supportCaseFilterValue);
        List<AggregationOperation> operations = new ArrayList<>();
        operations.add(context -> new Document("$match", new Document("$and", List.of(
                new Document("channelType", new Document(
                        "$in",
                        List.of(CHAT_CHANNEL_APP_SUPPORT, CHAT_CHANNEL_SUPPORT_CASE))),
                new Document("supportCase.status", new Document("$exists", true)),
                new Document("id", new Document("$type", "string").append("$ne", ""))))));
        operations.add(context -> new Document("$match", new Document("supportBaseGroupId", actor.getWorkspaceGroupId())));
        operations.add(context -> new Document("$addFields", new Document(
                "_supportViewerCopy",
                new Document("$cond", List.of(
                        new Document("$eq", List.of("$ownerUserId", userId)),
                        1,
                        0)))));
        operations.add(context -> new Document("$sort", new Document()
                .append("_supportViewerCopy", -1)
                .append("dateIso", -1)
                .append("_id", 1)));
        operations.add(context -> new Document("$group", new Document()
                .append("_id", "$id")
                .append("selected", new Document("$first", "$$ROOT"))));
        operations.add(context -> new Document("$replaceRoot", new Document("newRoot", "$selected")));
        Document selectedCaseMatch = supportCaseSelectionMatchDocument(
                rangeStartMs,
                rangeEndMs,
                supportCaseFilter);
        if (!selectedCaseMatch.isEmpty()) {
            operations.add(context -> new Document("$match", selectedCaseMatch));
        }
        operations.add(context -> new Document("$facet", new Document()
                .append("metadata", List.of(new Document("$count", "total")))
                .append("items", List.of(
                        new Document("$sort", chatPageSortDocument(sort, sortAscending)),
                        new Document("$skip", offset),
                        new Document("$limit", limit)))));

        AggregationResults<Document> aggregationResults = mongoTemplate.aggregate(
                Aggregation.newAggregation(operations),
                "chats",
                Document.class);
        Document aggregationResult = aggregationResults.getUniqueMappedResult();
        List<Document> metadata = aggregationDocuments(
                aggregationResult == null ? null : aggregationResult.get("metadata"));
        int total = metadata.isEmpty()
                ? 0
                : safePageTotal(aggregationNumber(metadata.get(0).get("total")));
        List<Chat> pageRecords = aggregationDocuments(
                aggregationResult == null ? null : aggregationResult.get("items")).stream()
                .map(document -> mongoTemplate.getConverter().read(Chat.class, document))
                .filter(Objects::nonNull)
                .toList();
        List<ChatDto> items = chatDtosWithMetrics(pageRecords);
        int endOffset = offset + items.size();
        String nextCursor = endOffset < total && !items.isEmpty()
                ? Integer.toString(endOffset)
                : null;
        return chatPageResponse(userId, items, total, nextCursor);
    }

    private ChatPageResponseDto chatPageResponse(
            String userId,
            List<ChatDto> items,
            int total,
            String nextCursor) {
        UserMenuCountersDto counters = profilePresentation.queryMenuCounters(userId);
        return new ChatPageResponseDto(
                items,
                total,
                nextCursor,
                normalizeCount(counters.chats()),
                counters.chat());
    }

    public List<ChatMessageDto> querySharedMessages(String chatId, String requestedUserId, String kind) {
        String userId = resolveChatActor(chatId, requireResolvedUserId(requestedUserId));
        ChatDocumentsSnapshot snapshot = requireChat(chatId, userId);
        if (!"event".equals(kind) && !"asset".equals(kind)) {
            throw new ResponseStatusException(HttpStatus.BAD_REQUEST, "Unsupported share kind.");
        }
        return chatMessageMapper.toDtos(
                chatMessagesRepository.findActiveSharesBySender(snapshot.chatId(), userId, kind), userId);
    }

    public ChatMembersPageResponseDto queryMembersPage(
            String chatId,
            String requestedUserId,
            Integer limitValue,
            String cursor,
            Boolean pendingOnly) {
        String userId = resolveChatActor(chatId, requireResolvedUserId(requestedUserId));
        ChatDocumentsSnapshot snapshot = requireChat(chatId, userId);
        Chat memberSource = snapshot.viewerChat() == null
                ? snapshot.chatDocuments().get(0)
                : snapshot.viewerChat();
        String memberOwnerType = memberOwnerType(chatChannelType(memberSource));
        String memberOwnerId = normalizeId(memberSource.getOwnerId());
        int limit = normalizeChatPageLimit(limitValue);
        int offset = parseChatCursorOffset(cursor);
        if (memberPages != null && StringUtils.hasText(memberOwnerType) && StringUtils.hasText(memberOwnerId)) {
            return memberPages.query(memberOwnerType, memberOwnerId, pendingOnly, offset, limit);
        }

        List<String> memberIds = safeMemberIds(memberSource.getMemberIds()).stream()
                .map(ChatRecordValues::normalizeId)
                .filter(StringUtils::hasText)
                .distinct()
                .toList();
        if (memberIds.isEmpty() || Boolean.TRUE.equals(pendingOnly)) {
            return new ChatMembersPageResponseDto(List.of(), 0, null);
        }

        var profiles = profileDirectory.pageByUserIdIn(memberIds, offset, limit);
        long total = profiles.size() < limit && (offset == 0 || !profiles.isEmpty())
                ? (long) offset + profiles.size() : profileDirectory.countByUserIdIn(memberIds);
        List<ChatMemberDto> items = profiles.stream()
                .map(user -> chatMapper.toMemberDto(
                        user,
                        MEMBER_STATUS_ACCEPTED))
                .filter(Objects::nonNull)
                .toList();
        int nextOffset = offset + items.size();
        return new ChatMembersPageResponseDto(
                items,
                safePageTotal(total),
                nextOffset < total && !items.isEmpty() ? Integer.toString(nextOffset) : null);
    }

    public ChatMessageDto ensureInitialSystemMessage(String chatId, String text, String systemType) {
        return ensureInitialSystemMessageResult(chatId, text, systemType).message();
    }

    private InitialSystemMessageResult ensureInitialSystemMessageResult(
            String chatId,
            String text,
            String systemType) {
        String normalizedChatId = normalizeId(chatId);
        String normalizedText = normalizeText(text);
        String normalizedSystemType = firstNonBlank(systemType, "welcome");
        if (!StringUtils.hasText(normalizedChatId) || !StringUtils.hasText(normalizedText)) {
            return new InitialSystemMessageResult(null, false);
        }
        List<Chat> chatDocuments = ensureOwnerCopies(chatsRepository.findByChatId(normalizedChatId));
        if (chatDocuments.isEmpty()) {
            return new InitialSystemMessageResult(null, false);
        }

        String messageId = "system:" + normalizedSystemType;
        ChatMessage existing = chatMessagesRepository
                .findByChatIdAndMessageId(normalizedChatId, messageId)
                .orElse(null);
        if (existing != null) {
            return new InitialSystemMessageResult(chatMessageMapper.toDto(existing, ""), false);
        }

        ChatMessage message = buildSystemMessage(normalizedText, normalizedSystemType);
        message.setId(messageId);
        message.setSender("MyScoutee System");
        message.setChatId(normalizedChatId);
        message.setMongoId(ChatMessage.buildMongoId(normalizedChatId, messageId));
        message.refreshMessageSearchFields();
        try {
            chatMessagesRepository.insert(message);
        } catch (DuplicateKeyException duplicate) {
            ChatMessage concurrentlyInserted = chatMessagesRepository
                    .findByChatIdAndMessageId(normalizedChatId, messageId)
                    .orElseThrow(() -> duplicate);
            return new InitialSystemMessageResult(chatMessageMapper.toDto(concurrentlyInserted, ""), false);
        }

        ChatStreamEvent streamEvent = chatMessageMapper.toStreamEvent(normalizedChatId, message);
        CompletableFuture<Boolean> redisPublish = publishChatEventAsync(streamEvent);
        List<Chat> updatedDocuments = updateChatSummaries(chatDocuments, message, "", false);
        observeChatEventPublish(redisPublish, streamEvent);
        chatPushNotificationService.notifyRecipients(updatedDocuments, streamEvent);
        adminTelemetryService.record(
                "chat.message.system.initial",
                "chats",
                normalizedChatId,
                normalizedSystemType);
        return new InitialSystemMessageResult(chatMessageMapper.toDto(message, ""), true);
    }

    /** Reuse the chat's existing app-admin or resource-member management authority. */
    public boolean canModerateCall(String chatId, String userId) {
        String actor = resolveChatActor(normalizeId(chatId), normalizeId(userId));
        if (!hasChatAccess(chatId, actor)) return false;
        if (isAdminUser(findUser(actor))) return true;
        Chat chat = chatsRepository.findByOwnerUserIdAndChatId(actor, chatId).orElse(null);
        if (chat == null) chat = chatsRepository.findByChatId(chatId).stream().findFirst().orElse(null);
        if (chat == null) return false;
        ChatOwnerParts parts = chatOwnerParts(chat);
        if (StringUtils.hasText(parts.eventId()) && accessControlService.canManageMembers(OWNER_TYPE_EVENT, parts.eventId(), actor)) return true;
        if (StringUtils.hasText(parts.groupId()) && accessControlService.canManageMembers(OWNER_TYPE_GROUP, parts.groupId(), actor)) return true;
        return false;
    }

    @Override
    List<Chat> updateChatSummaries(
            List<Chat> chatDocuments,
            ChatMessage message,
            String lastSenderId,
            boolean clearUnreadForSender) {
        if (chatDocuments == null || chatDocuments.isEmpty() || message == null) {
            return List.of();
        }
        List<Chat> updatedDocuments = new ArrayList<>(chatDocuments.size());
        List<ChatCounterChange> counterChanges = new ArrayList<>();
        BulkOperations bulk = mongoTemplate.bulkOps(BulkOperations.BulkMode.UNORDERED, Chat.class);
        boolean hasBulkUpdates = false;
        String summary = chatMessageMapper.summary(message);
        String sentAtIso = message.getSentAtIso();
        String normalizedLastSenderId = normalizeId(lastSenderId);
        for (Chat existing : chatDocuments) {
            if (existing == null || !StringUtils.hasText(existing.getMongoId())) {
                continue;
            }
            Chat next = copyChat(existing);
            next.setLastMessage(summary);
            next.setLastSenderId(normalizedLastSenderId);
            next.setDateIso(sentAtIso);
            boolean senderCopy = clearUnreadForSender && normalizedLastSenderId.equals(normalizeId(next.getOwnerUserId()));
            next.setUnread(senderCopy ? 0 : normalizeCount(existing.getUnread()) + 1);
            next.setRevision(nextChatRevision(existing));
            updatedDocuments.add(next);
            int unreadDelta = normalizeCount(next.getUnread()) - normalizeCount(existing.getUnread());
            if (unreadDelta != 0) {
                counterChanges.add(new ChatCounterChange(next, unreadDelta));
            }

            Update update = new Update()
                    .set("lastMessage", next.getLastMessage())
                    .set("lastSenderId", next.getLastSenderId())
                    .set("dateIso", next.getDateIso())
                    .set("unread", next.getUnread())
                    .inc("revision", 1L);
            bulk.updateOne(Query.query(Criteria.where("_id").is(existing.getMongoId())), update);
            hasBulkUpdates = true;
        }
        if (hasBulkUpdates) {
            bulk.execute();
            incrementStoredChatCounters(counterChanges);
            evictChatOwnerReadCaches(updatedDocuments);
        }
        return updatedDocuments;
    }

    @Override
    void applyReadDelta(Chat chat, String viewerUserId, int delta) {
        super.applyReadDelta(chat, viewerUserId, delta);
        profilePresentation.evictUserReadCaches(viewerUserId);
    }

    @Override
    String chatCounterContextField(String channelType) {
        return switch (safeText(channelType)) {
            case CHAT_CHANNEL_MAIN_EVENT -> "event";
            case CHAT_CHANNEL_OPTIONAL_SUB_EVENT -> "subEvent";
            case CHAT_CHANNEL_GROUP_SUB_EVENT -> "group";
            case CHAT_CHANNEL_SERVICE_EVENT -> "service";
            case "contact" -> "contacts";
            case "campaign" -> "campaign";
            case "case" -> "cases";
            case CHAT_CHANNEL_GROUP_SUPPORT -> "groupSupport";
            case CHAT_CHANNEL_APP_SUPPORT, CHAT_CHANNEL_SUPPORT_CASE -> "appSupport";
            default -> "";
        };
    }

    void evictChatOwnerReadCaches(List<Chat> chatDocuments) {
        Set<String> ownerUserIds = new LinkedHashSet<>();
        for (Chat chat : chatDocuments == null ? List.<Chat>of() : chatDocuments) {
            if (chat != null && StringUtils.hasText(chat.getOwnerUserId())) {
                ownerUserIds.add(normalizeId(chat.getOwnerUserId()));
            }
        }
        profilePresentation.evictUserReadCaches(ownerUserIds);
    }

    ChatDto toChatDto(Chat chat) {
        return chatMapper.toDto(chat);
    }

    ChatDto toChatDto(Chat chat, Map<String, ProfileSummary> usersById) {
        return chatMapper.toDto(chat, usersById);
    }

    private List<ChatDto> chatDtosWithMetrics(List<Chat> records) {
        List<Chat> safeRecords = records == null ? List.of() : records;
        Map<String, ProfileSummary> usersById = chatMemberUsers(safeRecords);
        if (pagePresentation != null) return pagePresentation.present(safeRecords, usersById);
        return safeRecords.stream().map(record -> chatMapper.toDto(record, usersById))
                .filter(Objects::nonNull).toList();
    }

    @Override
    boolean hasChatAccess(Chat chat, String userId) {
        if (chat == null || !StringUtils.hasText(userId)) {
            return false;
        }
        String normalizedUserId = normalizeId(userId);
        for (var restriction : accessRestrictions) {
            if (!restriction.allows(chat, normalizedUserId)) return false;
        }
        if (normalizedUserId.equals(normalizeId(chat.getOwnerUserId()))) {
            return true;
        }
        ProfileSummary admin = isSupportCaseChat(chat) ? findUser(normalizedUserId) : null;
        if (admin != null && isSupportCaseChat(chat) && isAdminUser(admin)) {
            return Objects.equals(admin.getWorkspaceGroupId(), chat.getSupportBaseGroupId());
        }
        if (chat.getMemberIds() == null) {
            return false;
        }
        return chat.getMemberIds().stream()
                .map(ChatRecordValues::normalizeId)
                .anyMatch(normalizedUserId::equals);
    }

    private String normalizeChatContextFilter(String value) {
        String normalized = safeText(value);
        if ("event".equalsIgnoreCase(normalized)
                || "subEvent".equalsIgnoreCase(normalized)
                || "group".equalsIgnoreCase(normalized)
                || "service".equalsIgnoreCase(normalized)
                || "campaign".equalsIgnoreCase(normalized)
                || "cases".equalsIgnoreCase(normalized)
                || "contacts".equalsIgnoreCase(normalized)
                || "groupSupport".equalsIgnoreCase(normalized)
                || "appSupport".equalsIgnoreCase(normalized)) {
            return normalized;
        }
        return "all";
    }

    private boolean matchesChatContextFilter(ChatDto item, String contextFilter) {
        if (!StringUtils.hasText(contextFilter) || "all".equalsIgnoreCase(contextFilter)) {
            return true;
        }
        String channelType = safeText(item == null ? null : item.channelType());
        if ("event".equalsIgnoreCase(contextFilter)) {
            return "mainEvent".equalsIgnoreCase(channelType);
        }
        if ("subEvent".equalsIgnoreCase(contextFilter)) {
            return "optionalSubEvent".equalsIgnoreCase(channelType);
        }
        if ("group".equalsIgnoreCase(contextFilter)) {
            return "groupSubEvent".equalsIgnoreCase(channelType);
        }
        if ("service".equalsIgnoreCase(contextFilter)) {
            return "serviceEvent".equalsIgnoreCase(channelType);
        }
        if ("campaign".equals(contextFilter)) return "campaign".equals(channelType);
        if ("cases".equals(contextFilter)) return "case".equals(channelType);
        if ("contacts".equalsIgnoreCase(contextFilter)) return "contact".equals(channelType);
        if ("groupSupport".equalsIgnoreCase(contextFilter)) return CHAT_CHANNEL_GROUP_SUPPORT.equals(channelType);
        if ("appSupport".equalsIgnoreCase(contextFilter)) {
            return "appSupport".equalsIgnoreCase(channelType)
                    || "supportCase".equalsIgnoreCase(channelType);
        }
        return true;
    }

    private boolean matchesSupportCaseFilter(ChatDto item, String supportCaseFilter) {
        String normalizedFilter = normalizeSupportCaseFilter(supportCaseFilter);
        if (SUPPORT_CASE_FILTER_ALL.equals(normalizedFilter)) {
            return true;
        }
        return normalizedFilter.equals(normalizeSupportCaseStatus(item == null || item.supportCase() == null
                ? null
                : item.supportCase().status()));
    }

    boolean isAdminUser(ProfileSummary user) {
        return adminMenuCounterService.isAdminUser(user);
    }

    private Criteria chatPageCriteria(
            String userId,
            String contextFilter,
            String rangeStartIso,
            String rangeEndIso,
            boolean supportCasesOnly,
            String supportCaseFilter) {
        List<Criteria> criteria = new ArrayList<>();
        criteria.add(Criteria.where("ownerUserId").is(normalizeId(userId)));
        String normalizedContext = normalizeChatContextFilter(contextFilter);
        if ("event".equals(normalizedContext)) {
            criteria.add(Criteria.where("channelType").is(CHAT_CHANNEL_MAIN_EVENT));
        } else if ("subEvent".equals(normalizedContext)) {
            criteria.add(Criteria.where("channelType").is(CHAT_CHANNEL_OPTIONAL_SUB_EVENT));
        } else if ("group".equals(normalizedContext)) {
            criteria.add(Criteria.where("channelType").is(CHAT_CHANNEL_GROUP_SUB_EVENT));
        } else if ("service".equals(normalizedContext)) {
            criteria.add(Criteria.where("channelType").is(CHAT_CHANNEL_SERVICE_EVENT));
        } else if ("campaign".equals(normalizedContext) || "cases".equals(normalizedContext)) {
            criteria.add(Criteria.where("channelType").is("cases".equals(normalizedContext) ? "case" : "campaign"));
        } else if ("contacts".equals(normalizedContext)) {
            criteria.add(Criteria.where("channelType").is("contact"));
        } else if ("groupSupport".equals(normalizedContext)) {
            criteria.add(Criteria.where("channelType").is(CHAT_CHANNEL_GROUP_SUPPORT));
        } else if ("appSupport".equals(normalizedContext)) {
            criteria.add(Criteria.where("channelType").in(CHAT_CHANNEL_APP_SUPPORT, CHAT_CHANNEL_SUPPORT_CASE));
        }
        if (supportCasesOnly) {
            criteria.add(Criteria.where("supportCase.status").exists(true));
            String normalizedSupportFilter = normalizeSupportCaseFilter(supportCaseFilter);
            if (!SUPPORT_CASE_FILTER_ALL.equals(normalizedSupportFilter)) {
                criteria.add(Criteria.where("supportCase.status").is(normalizedSupportFilter));
            }
        }
        String normalizedRangeStart = safeText(rangeStartIso);
        String normalizedRangeEnd = safeText(rangeEndIso);
        if (StringUtils.hasText(normalizedRangeStart) || StringUtils.hasText(normalizedRangeEnd)) {
            Criteria dateCriteria = Criteria.where("dateIso");
            if (StringUtils.hasText(normalizedRangeStart)) {
                dateCriteria = dateCriteria.gte(normalizedRangeStart);
            }
            if (StringUtils.hasText(normalizedRangeEnd)) {
                dateCriteria = dateCriteria.lte(normalizedRangeEnd);
            }
            criteria.add(dateCriteria);
        }
        return new Criteria().andOperator(criteria.toArray(Criteria[]::new));
    }

    private record InitialSystemMessageResult(ChatMessageDto message, boolean inserted) {
    }

}
