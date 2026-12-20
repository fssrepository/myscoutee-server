package com.raxim.myscoutee.domain.affinity.service;

import com.raxim.myscoutee.domain.accounts.service.HomeUserProfileService;
import com.raxim.myscoutee.domain.accounts.service.OrganizerFollowingService;
import com.raxim.myscoutee.domain.administration.service.AdminTelemetryService;

import static org.assertj.core.api.Assertions.assertThat;
import static org.mockito.ArgumentMatchers.any;
import static org.mockito.ArgumentMatchers.anyCollection;
import static org.mockito.ArgumentMatchers.anyList;
import static org.mockito.ArgumentMatchers.anyString;
import static org.mockito.ArgumentMatchers.eq;
import static org.mockito.Mockito.atLeastOnce;
import static org.mockito.Mockito.inOrder;
import static org.mockito.Mockito.lenient;
import static org.mockito.Mockito.never;
import static org.mockito.Mockito.verify;
import static org.mockito.Mockito.when;

import java.util.ArrayList;
import java.util.Collection;
import java.util.List;
import java.util.Map;
import java.util.Optional;

import org.bson.Document;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.extension.ExtendWith;
import org.mockito.InOrder;
import org.mockito.ArgumentCaptor;
import org.mockito.Mock;
import org.mockito.junit.jupiter.MockitoExtension;
import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.data.mongodb.core.BulkOperations;
import org.springframework.data.mongodb.core.FindAndReplaceOptions;
import org.springframework.data.mongodb.core.query.Query;

import com.mongodb.client.MongoCollection;
import com.mongodb.client.model.BulkWriteOptions;
import com.mongodb.client.model.UpdateOneModel;
import com.mongodb.client.model.WriteModel;
import com.raxim.myscoutee.domain.affinity.document.AffinityConfig;
import com.raxim.myscoutee.domain.affinity.document.UserRate;
import com.raxim.myscoutee.domain.accounts.document.Users;
import com.raxim.myscoutee.domain.affinity.dto.RatesDtos.ActivityRatePageResponseDto;
import com.raxim.myscoutee.domain.affinity.dto.RatesDtos.UserRateRecordDto;
import com.raxim.myscoutee.domain.affinity.dto.RatesDtos.UserRatesSyncRequestDto;
import com.raxim.myscoutee.domain.affinity.dto.RatesDtos.UserRatesSyncResponseDto;
import com.raxim.myscoutee.domain.affinity.repository.AffinityConfigsRepository;
import com.raxim.myscoutee.domain.accounts.repository.UserExperienceProfilesRepository;
import com.raxim.myscoutee.domain.affinity.repository.UserRatesRepository;
import com.raxim.myscoutee.domain.accounts.repository.UsersRepository;
import com.raxim.myscoutee.domain.notifications.service.NotificationOutboxService;
import com.raxim.myscoutee.domain.notifications.api.NotificationDelivery.NotificationIntent;

@ExtendWith(MockitoExtension.class)
@org.junit.jupiter.api.Tag("standard")
class UserRatesServiceTest {
    @Mock
    private UserRatesRepository userRatesRepository;
    @Mock
    private UsersRepository usersRepository;
    @Mock
    private HomeUserProfileService homeUserProfileService;
    @Mock
    private AffinityConfigsRepository affinityConfigsRepository;
    @Mock
    private UserExperienceProfilesRepository userExperienceProfilesRepository;
    @Mock
    private UserAffinityEdgeService userAffinityEdgeService;
    @Mock
    private MongoTemplate mongoTemplate;
    @Mock
    private BulkOperations rateWrites;
    @Mock
    private AdminTelemetryService adminTelemetryService;
    @Mock
    private NotificationOutboxService notificationOutboxService;
    @Mock
    private MongoCollection<Document> friendshipCollection;

    private com.raxim.myscoutee.domain.accounts.api.RatingProfiles ratingProfiles() {
        org.springframework.test.util.ReflectionTestUtils.setField(homeUserProfileService, "usersRepository", usersRepository);
        lenient().doCallRealMethod().when(homeUserProfileService).queryRatingProfiles(anyCollection());
        return homeUserProfileService;
    }

    @Test
    void syncOnlyWritesTheActorsOwnRatingInAMixedBatch() {
        var existing = singleRate("other-rate", "u2", "u3", 9);
        existing.setSyncKey("other-key");
        var service = syncService("u1", Map.of(
                "u1", user("u1", "First", List.of()),
                "u2", user("u2", "Second", List.of()),
                "u3", user("u3", "Third", List.of())), List.of());
        when(userRatesRepository.findBySyncKey(anyString())).thenAnswer(invocation ->
                "other-key".equals(invocation.getArgument(0)) ? Optional.of(existing) : Optional.empty());

        var response = service.sync(new UserRatesSyncRequestDto(List.of(
                rating("foreign-owner", "u2", "u1"),
                rating("other-key", "u1", "u2"),
                rating("own-key", "u1", "u3"))));

        assertThat(response.failedRateIds()).containsExactly("foreign-owner", "other-key");
        assertThat(response.syncedRateIds()).containsExactly("own-key");
        assertThat(savedRates()).extracting(UserRate::getSyncKey).containsExactly("own-key");
        assertThat(existing.getOwnerUserId()).isEqualTo("u2");
        assertThat(existing.getRelatedUserId()).isEqualTo("u3");
        verify(homeUserProfileService).resolveRatingSession(null);
    }

    private UserRateRecordDto rating(String key, String owner, String target) {
        return new UserRateRecordDto(key, owner, target, 7, "single", "2026-05-08T10:00:00Z",
                "2026-05-08T10:01:00Z", owner, null, "given", null, null, null,
                7, 0, "Mingle", "2026-05-08T10:00:00Z", null, null);
    }

    @Test
    void syncEnqueuesSingleRatingForRelatedUserAfterPersistence() {
        Users owner = user("u1", "Owner", List.of("music"));
        Users related = user("u2", "Related", List.of("music"));
        UserRatesService service = syncService("u1", Map.of("u1", owner, "u2", related), List.of());
        when(userRatesRepository.findBySyncKey("sync-notification-single")).thenReturn(Optional.empty());

        service.sync(new UserRatesSyncRequestDto(List.of(new UserRateRecordDto(
                "sync-notification-single",
                "u1",
                "u2",
                8,
                "single",
                "2026-05-08T10:00:00Z",
                "2026-05-08T10:01:00Z",
                "u1",
                null,
                "given",
                null,
                null,
                null,
                null,
                null,
                null,
                "2026-05-08T10:00:00Z",
                null, null))));

        UserRate saved = singleSavedRate();
        ArgumentCaptor<NotificationIntent> intentCaptor = ArgumentCaptor.forClass(NotificationIntent.class);
        verify(notificationOutboxService).enqueue(intentCaptor.capture());
        NotificationIntent intent = intentCaptor.getValue();
        assertThat(intent.type()).isEqualTo("user-rated");
        assertThat(intent.entityType()).isEqualTo("user-rate");
        assertThat(intent.entityId()).isEqualTo(saved.getId());
        assertThat(intent.recipientScope()).isEqualTo("rated-users");
        assertThat(intent.recipientUserIds()).containsExactly("u2");
        assertThat(intent.clickUrl()).isEqualTo("/game?ratings=1");
        assertThat(intent.createdUser()).isEqualTo("u1");
        assertThat(intent.payload())
                .containsEntry("rateId", saved.getId())
                .containsEntry("mode", "single")
                .containsEntry("senderUserId", "u1");

        InOrder persistenceOrder = inOrder(rateWrites, notificationOutboxService);
        persistenceOrder.verify(rateWrites).execute();
        persistenceOrder.verify(notificationOutboxService).enqueue(any(NotificationIntent.class));
    }

    @Test
    void syncEnqueuesPairRatingForBothRatedUsersButNotOwner() {
        Users owner = user("owner", "Owner", List.of("music"));
        Users first = user("u1", "First", List.of("music"));
        Users second = user("u2", "Second", List.of("music"));
        UserRatesService service = syncService("owner",
                Map.of("owner", owner, "u1", first, "u2", second),
                List.of());
        when(userRatesRepository.findBySyncKey("sync-notification-pair")).thenReturn(Optional.empty());

        service.sync(new UserRatesSyncRequestDto(List.of(new UserRateRecordDto(
                "sync-notification-pair",
                "u1",
                "u2",
                7,
                "pair",
                "2026-05-08T10:00:00Z",
                "2026-05-08T10:01:00Z",
                "owner",
                null,
                "given",
                null,
                null,
                null,
                null,
                null,
                null,
                "2026-05-08T10:00:00Z",
                null, null))));

        ArgumentCaptor<NotificationIntent> intentCaptor = ArgumentCaptor.forClass(NotificationIntent.class);
        verify(notificationOutboxService).enqueue(intentCaptor.capture());
        assertThat(intentCaptor.getValue().recipientUserIds()).containsExactly("u1", "u2");
        assertThat(intentCaptor.getValue().recipientUserIds()).doesNotContain("owner");
        assertThat(savedRates()).hasSize(2).last().satisfies(summary -> {
            assertThat(summary.getAggregated()).isTrue();
            assertThat(summary.getOwnerUserId()).isNull();
            assertThat(summary.getScoreReceived()).isEqualTo(7);
            assertThat(summary.getVoteCount()).isOne();
        });
        verify(userRatesRepository, never()).saveAll(anyList());
    }

    @Test
    void syncDoesNotEnqueueRatingForUnchangedOfflineRetry() {
        Users owner = user("u1", "Owner", List.of("music"));
        Users related = user("u2", "Related", List.of("music"));
        UserRate existing = singleRate("stored-rate-id", "u1", "u2", 8);
        existing.setSyncKey("sync-notification-retry");
        UserRatesService service = syncService("u1", Map.of("u1", owner, "u2", related), List.of());
        when(userRatesRepository.findBySyncKey("sync-notification-retry")).thenReturn(Optional.of(existing));
        when(userRatesRepository.findByOwnerUserIdAndMode("u1", "single")).thenReturn(List.of(existing));

        service.sync(new UserRatesSyncRequestDto(List.of(new UserRateRecordDto(
                "sync-notification-retry",
                "u1",
                "u2",
                8,
                "single",
                "2026-05-08T10:00:00Z",
                "2026-05-08T10:01:00Z",
                "u1",
                null,
                "given",
                null,
                null,
                null,
                null,
                null,
                null,
                "2026-05-08T10:00:00Z",
                null, null))));

        verify(notificationOutboxService, never()).enqueue(any(NotificationIntent.class));
    }

    @Test
    void sharedSingleRatingShowsBothScoresFromEachViewersPerspective() {
        UserRate record = singleRate("shared-rating", "u2", "u1", 3);
        record.setScoreReceived(4);
        record.setMet(true);
        UserRatesService service = queryService(Map.of(
                "u1", user("u1", "First", List.of("music")),
                "u2", user("u2", "Second", List.of("music"))), List.of(record));

        assertThat(service.queryActivityRatePage("u1", "single", "met", "date", "desc",
                null, false, null, 10, null, null).items()).singleElement().satisfies(item -> {
            assertThat(item.scoreGiven()).isEqualTo(4);
            assertThat(item.scoreReceived()).isEqualTo(3);
            assertThat(item.direction()).isEqualTo("met");
        });
        assertThat(service.queryRateItemsByUser("u2")).singleElement().satisfies(item -> {
            assertThat(item.scoreGiven()).isEqualTo(3);
            assertThat(item.scoreReceived()).isEqualTo(4);
        });
        record.setMet(false);
        assertThat(service.queryRateItemsByUser("u1")).singleElement()
                .satisfies(item -> assertThat(item.direction()).isEqualTo("mutual"));
        record.setScoreReceived(0);
        assertThat(service.queryRateItemsByUser("u1")).singleElement().satisfies(item -> {
            assertThat(item.scoreGiven()).isZero();
            assertThat(item.scoreReceived()).isEqualTo(3);
            assertThat(item.direction()).isEqualTo("received");
        });
    }

    @Test
    void metEvidenceUsesMetOnlyWhileEmptyOrMutuallyRated() {
        UserRate record = singleRate("met-rating", "u2", "u1", 0);
        record.setScoreReceived(0);
        record.setMet(true);
        UserRatesService service = queryService(Map.of(
                "u1", user("u1", "First", List.of("music")),
                "u2", user("u2", "Second", List.of("music"))), List.of(record));

        assertThat(service.queryRateItemsByUser("u1")).singleElement()
                .satisfies(item -> assertThat(item.direction()).isEqualTo("met"));
        assertThat(service.queryRateItemsByUser("u2")).singleElement()
                .satisfies(item -> assertThat(item.direction()).isEqualTo("met"));

        record.setScoreGiven(7);
        assertThat(service.queryRateItemsByUser("u2")).singleElement()
                .satisfies(item -> assertThat(item.direction()).isEqualTo("given"));
        assertThat(service.queryRateItemsByUser("u1")).singleElement()
                .satisfies(item -> assertThat(item.direction()).isEqualTo("received"));

        record.setScoreReceived(8);
        assertThat(service.queryRateItemsByUser("u1")).singleElement()
                .satisfies(item -> assertThat(item.direction()).isEqualTo("met"));
        assertThat(service.queryRateItemsByUser("u2")).singleElement()
                .satisfies(item -> assertThat(item.direction()).isEqualTo("met"));
    }

    @Test
    void syncProjectsConnectionOnlyForMutualMetRate() {
        Users first = user("u1", "First", List.of("music"));
        Users second = user("u2", "Second", List.of("music"));
        UserRate existing = singleRate("event-met-rate", "u1", "u2", 8);
        existing.setScoreReceived(0);
        existing.setMet(true);
        existing.setMetEventId("event-1");
        existing.setEventName("Mingle");
        UserRatesService service = syncService("u2", Map.of("u1", first, "u2", second), List.of(existing));
        when(userRatesRepository.findBySyncKey("event-met-rate")).thenReturn(Optional.of(existing));
        when(mongoTemplate.getCollection("userFriendships")).thenReturn(friendshipCollection);
        List<WriteModel<Document>> writes = new ArrayList<>();
        when(friendshipCollection.bulkWrite(anyList(), any(BulkWriteOptions.class))).thenAnswer(invocation -> {
            writes.addAll(invocation.getArgument(0));
            return null;
        });

        service.sync(new UserRatesSyncRequestDto(List.of(new UserRateRecordDto(
                "event-met-rate",
                "u1",
                "u2",
                7,
                "single",
                "2026-05-08T10:00:00Z",
                "2026-05-08T10:01:00Z",
                "u2",
                null,
                "met",
                null,
                null,
                null,
                7,
                8,
                "Mingle",
                "2026-05-08T10:00:00Z",
                null, null))));

        assertThat(writes).hasSize(1);
        UpdateOneModel<Document> connection = (UpdateOneModel<Document>) writes.get(0);
        assertThat(connection.getFilter()).isEqualTo(new Document("_id", "2:u1u2"));
        assertThat(connection.getOptions().isUpsert()).isTrue();
        UserRate saved = singleSavedRate();
        assertThat(saved.getMet()).isTrue();
        assertThat(saved.getMutuallyRated()).isTrue();
        assertThat(saved.getMetEventId()).isEqualTo("event-1");
    }

    @org.junit.jupiter.params.ParameterizedTest
    @org.junit.jupiter.params.provider.CsvSource({"true,7,0", "true,0,8", "true,0,0", "false,7,8"})
    void meetingProjectionRequiresBothMetAndTwoRatings(boolean met, int given, int received) {
        UserRate record = singleRate("meeting", "u1", "u2", given);
        record.setMet(met);
        record.setScoreReceived(received);
        UserRatesService service = campaignAware(new UserRatesService(userRatesRepository, ratingProfiles(),
                homeUserProfileService, homeUserProfileService, profileReadState(), org.mockito.Mockito.mock(AffinityCalculationService.class),
                userAffinityEdgeService, mongoTemplate, adminTelemetryService, org.mockito.Mockito.mock(com.raxim.myscoutee.domain.accounts.service.OrganizerFollowingService.class)), mongoTemplate);
        when(userRatesRepository.findRelevantByUserIds(anyList())).thenReturn(List.of(record));
        service.projectRecordedMeetings(java.util.Set.of("u1", "u2"));
        verify(mongoTemplate, never()).getCollection("userFriendships");
    }

    @Test
    void meetingRecordedAfterMutualRatingsAlsoProjectsFriendship() {
        UserRate record = singleRate("meeting", "u1", "u2", 7);
        record.setMet(true);
        record.setScoreReceived(8);
        // Qualification comes from the ratings, not a potentially stale derived flag.
        record.setMutuallyRated(false);
        UserRatesService service = campaignAware(new UserRatesService(userRatesRepository, ratingProfiles(),
                homeUserProfileService, homeUserProfileService, profileReadState(), org.mockito.Mockito.mock(AffinityCalculationService.class),
                userAffinityEdgeService, mongoTemplate, adminTelemetryService, org.mockito.Mockito.mock(com.raxim.myscoutee.domain.accounts.service.OrganizerFollowingService.class)), mongoTemplate);
        when(userRatesRepository.findRelevantByUserIds(anyList())).thenReturn(List.of(record));
        when(mongoTemplate.getCollection("userFriendships")).thenReturn(friendshipCollection);
        service.projectRecordedMeetings(java.util.Set.of("u1", "u2"));
        verify(friendshipCollection).bulkWrite(anyList(), any(BulkWriteOptions.class));
    }

    @Test
    void meetingProjectionResolvesRatingsRecordedSeparatelyBeforeTheMeeting() {
        Users first = user("u1", "First", List.of("music"));
        Users second = user("u2", "Second", List.of("music"));
        UserRate meeting = singleRate("meeting", "u1", "u2", 7);
        meeting.setMet(true);
        meeting.setScoreReceived(0);
        UserRate reciprocal = singleRate("reciprocal", "u2", "u1", 8);
        when(affinityConfigsRepository.findFirstByKeyAndActiveTrueOrderByVersionDesc("default"))
                .thenReturn(Optional.of(AffinityConfig.defaults()));
        when(userRatesRepository.findRelevantByUserIds(anyList())).thenReturn(List.of(meeting, reciprocal));
        when(usersRepository.findByUserIdIn(anyCollection())).thenReturn(List.of(first, second));
        when(userExperienceProfilesRepository.findByUserIdIn(anyCollection())).thenReturn(List.of());
        AffinityCalculationService affinity = new AffinityCalculationService(affinityConfigsRepository,
                new com.raxim.myscoutee.domain.accounts.service.ProfileDirectoryService(usersRepository, null), userRatesRepository, new com.raxim.myscoutee.domain.accounts.service.ExperienceDirectoryService(userExperienceProfilesRepository), new com.raxim.myscoutee.domain.groups.service.GroupDirectoryService(org.mockito.Mockito.mock(com.raxim.myscoutee.domain.groups.repository.CommunityGroupsRepository.class), null));
        UserRatesService service = campaignAware(new UserRatesService(userRatesRepository, ratingProfiles(),
                homeUserProfileService, homeUserProfileService, profileReadState(), affinity, userAffinityEdgeService, mongoTemplate, adminTelemetryService, org.mockito.Mockito.mock(com.raxim.myscoutee.domain.accounts.service.OrganizerFollowingService.class)), mongoTemplate);
        when(mongoTemplate.getCollection("userFriendships")).thenReturn(friendshipCollection);
        service.projectRecordedMeetings(java.util.Set.of("u1", "u2"));
        ArgumentCaptor<List<UserRate>> meetings = ArgumentCaptor.captor();
        verify(userRatesRepository).saveAll(meetings.capture());
        UserRate saved = meetings.getValue().getFirst();
        assertThat(saved.getScoreReceived()).isEqualTo(8);
        assertThat(saved.getMutuallyRated()).isTrue();
        verify(friendshipCollection).bulkWrite(anyList(), any(BulkWriteOptions.class));
    }

    @Test
    void staleMetRatingPreservesCounterpartyScoreAndReturnsToMetForBothViewers() {
        Users first = user("u1", "First", List.of("music"));
        Users second = user("u2", "Second", List.of("music"));
        UserRate existing = singleRate("meeting", "u1", "u2", 8);
        existing.setSyncKey("meeting");
        existing.setScoreReceived(0);
        existing.setMet(true);
        existing.setMetEventId("event-1");
        UserRatesService service = syncService("u2", Map.of("u1", first, "u2", second), List.of(existing));
        when(userRatesRepository.findBySyncKey("meeting")).thenReturn(Optional.of(existing));
        when(mongoTemplate.getCollection("userFriendships")).thenReturn(friendshipCollection);
        // The second viewer submits an old, empty Met card after the first has rated.
        service.sync(new UserRatesSyncRequestDto(List.of(new UserRateRecordDto(
                "meeting", "u2", "u1", 7, "single", "2026-05-08T10:00:00Z",
                "2026-05-08T10:01:00Z", "u2", "meeting", "given", null, null, null,
                7, 0, "Mingle", "2026-05-08T10:00:00Z", null, null))));
        UserRate saved = singleSavedRate();
        assertThat(saved.getId()).isEqualTo("meeting");
        assertThat(saved.getOwnerUserId()).isEqualTo("u2");
        assertThat(saved.getScoreGiven()).isEqualTo(7);
        assertThat(saved.getScoreReceived()).isEqualTo(8);
        assertThat(saved.getMet()).isTrue();
        assertThat(saved.getMutuallyRated()).isTrue();
        verify(friendshipCollection).bulkWrite(anyList(), any(BulkWriteOptions.class));
        UserRatesService reader = queryService(Map.of("u1", first, "u2", second), List.of(saved));
        assertThat(reader.queryRateItemsByUser("u1")).singleElement().satisfies(item -> {
            assertThat(item.direction()).isEqualTo("met");
            assertThat(item.scoreGiven()).isEqualTo(8);
            assertThat(item.scoreReceived()).isEqualTo(7);
        });
        assertThat(reader.queryRateItemsByUser("u2")).singleElement().satisfies(item -> {
            assertThat(item.direction()).isEqualTo("met");
            assertThat(item.scoreGiven()).isEqualTo(7);
            assertThat(item.scoreReceived()).isEqualTo(8);
        });
    }

    @Test
    void syncCalculatesBackendOwnedAffinityBeforeSaveAndRecomputesEdges() {
        Users owner = user("u1", "Owner", List.of("music"));
        Users related = user("u2", "Related", List.of("music"));
        Map<String, Users> usersById = Map.of(
                "u1", owner,
                "u2", related);
        UserRate reciprocal = singleRate("reciprocal", "u2", "u1", 1);

        UserRatesService service = syncService("u1", usersById, List.of(reciprocal));
        when(userRatesRepository.findBySyncKey("sync-single")).thenReturn(Optional.empty());

        UserRatesSyncResponseDto response = service.sync(new UserRatesSyncRequestDto(List.of(new UserRateRecordDto(
                "sync-single",
                "u1",
                "u2",
                9,
                "single",
                "2026-05-08T10:00:00Z",
                "2026-05-08T10:01:00Z",
                "u1",
                null,
                "given",
                null,
                null,
                null,
                null,
                10,
                null,
                "2026-05-08T10:00:00Z",
                1200, null))));

        UserRate saved = singleSavedRate();
        assertThat(response.syncedRateIds()).containsExactly("sync-single");
        assertThat(response.failedRateIds()).isEmpty();
        assertThat(saved.getOwnerUserId()).isEqualTo("u1");
        assertThat(saved.getRelatedUserId()).isEqualTo("u2");
        assertThat(saved.getScoreGiven()).isEqualTo(9);
        assertThat(saved.getScoreReceived()).isEqualTo(1);
        assertThat(saved.getDistanceMetersExact()).isEqualTo(1200);
        assertThat(saved.getMutuallyRated()).isTrue();
        assertThat(saved.getAffinityScore()).isCloseTo(0.18d, org.assertj.core.data.Offset.offset(0.000001d));
        assertThat(saved.getEvidenceConfidence()).isEqualTo(1d);
        verify(userAffinityEdgeService).recomputeForRates(anyList());
    }

    @Test
    void syncReusesNaturalKeyRecordWhenClientSyncKeyChanges() {
        Users owner = user("u1", "Owner", List.of("music"));
        Users related = user("u2", "Related", List.of("music"));
        UserRate existing = singleRate("stored-rate-id", "u1", "u2", 4);
        existing.setSyncKey("old-client-sync-key");
        existing.setCreatedDate("2026-05-01T09:00:00Z");
        existing.setCreatedUser("u1");

        UserRatesService service = syncService("u1", Map.of("u1", owner, "u2", related), List.of());
        when(userRatesRepository.findBySyncKey("new-client-sync-key")).thenReturn(Optional.empty());
        when(userRatesRepository.findByOwnerUserIdAndMode("u1", "single")).thenReturn(List.of(existing));

        service.sync(new UserRatesSyncRequestDto(List.of(new UserRateRecordDto(
                "new-client-sync-key",
                "u1",
                "u2",
                8,
                "single",
                "2026-05-08T10:00:00Z",
                "2026-05-08T10:01:00Z",
                "u1",
                null,
                "given",
                null,
                null,
                null,
                null,
                null,
                null,
                "2026-05-08T10:00:00Z",
                null, null))));

        UserRate saved = singleSavedRate();
        assertThat(saved.getId()).isEqualTo("stored-rate-id");
        assertThat(saved.getSyncKey()).isEqualTo("new-client-sync-key");
        assertThat(saved.getCreatedDate()).isEqualTo("2026-05-01T09:00:00Z");
        assertThat(saved.getCreatedUser()).isEqualTo("u1");
        assertThat(saved.getScoreGiven()).isEqualTo(8);
    }

    @Test
    void syncPrefersNaturalKeyWhenClientSyncKeyBelongsToAnotherRate() {
        Users owner = user("u1", "Owner", List.of("music"));
        Users related = user("u2", "Related", List.of("music"));
        Users staleTarget = user("u3", "Stale target", List.of("music"));
        UserRate natural = singleRate("natural-rate-id", "u1", "u2", 4);
        natural.setSyncKey("natural-client-key");
        UserRate staleSyncKey = singleRate("stale-sync-rate-id", "u1", "u3", 2);
        staleSyncKey.setSyncKey("reused-client-key");

        UserRatesService service = syncService("u1",
                Map.of("u1", owner, "u2", related, "u3", staleTarget),
                List.of());
        when(userRatesRepository.findBySyncKey("reused-client-key")).thenReturn(Optional.of(staleSyncKey));
        when(userRatesRepository.findByOwnerUserIdAndMode("u1", "single")).thenReturn(List.of(natural, staleSyncKey));

        service.sync(new UserRatesSyncRequestDto(List.of(new UserRateRecordDto(
                "reused-client-key",
                "u1",
                "u2",
                9,
                "single",
                "2026-05-08T10:00:00Z",
                "2026-05-08T10:01:00Z",
                "u1",
                null,
                "given",
                null,
                null,
                null,
                null,
                null,
                null,
                "2026-05-08T10:00:00Z",
                null, null))));

        UserRate saved = singleSavedRate();
        assertThat(saved.getId()).isEqualTo("natural-rate-id");
        assertThat(saved.getSyncKey()).isEqualTo("natural-client-key");
        assertThat(saved.getRelatedUserId()).isEqualTo("u2");
        assertThat(saved.getScoreGiven()).isEqualTo(9);
    }

    @Test
    void syncKeepsFriendsInCommonOnSingleRatesOnlyAndInsideNetworkOnPairRatesOnly() {
        Users owner = user("owner", "Owner", List.of("music"));
        Users friend = user("friend", "Friend", List.of("music"));
        Users first = user("u1", "First", List.of("music"));
        Users second = user("u2", "Second", List.of("music"));
        Users third = user("u3", "Third", List.of("music"));
        Map<String, Users> usersById = Map.of(
                "owner", owner,
                "friend", friend,
                "u1", first,
                "u2", second,
                "u3", third);

        UserRatesService service = syncService("owner", usersById, List.of());
        when(userRatesRepository.findBySyncKey(anyString())).thenReturn(Optional.empty());

        service.sync(new UserRatesSyncRequestDto(List.of(
                new UserRateRecordDto(
                        "sync-friends-single",
                        "owner",
                        "u1",
                        7,
                        "single",
                        "2026-05-08T10:00:00Z",
                        "2026-05-08T10:01:00Z",
                        "owner",
                        null,
                        "given",
                        "friends-in-common",
                        "friend",
                        2,
                        null,
                        null,
                        null,
                        "2026-05-08T10:00:00Z",
                        null, null),
                new UserRateRecordDto(
                        "sync-inside-pair",
                        "u1",
                        "u2",
                        8,
                        "pair",
                        "2026-05-08T10:00:00Z",
                        "2026-05-08T10:01:00Z",
                        "owner",
                        null,
                        "given",
                        "separated-friends",
                        "friend",
                        2,
                        null,
                        null,
                        null,
                        "2026-05-08T10:00:00Z",
                        null, null),
                new UserRateRecordDto(
                        "sync-wrong-pair-social",
                        "u1",
                        "u3",
                        8,
                        "pair",
                        "2026-05-08T10:00:00Z",
                        "2026-05-08T10:01:00Z",
                        "owner",
                        null,
                        "given",
                        "friends-in-common",
                        "friend",
                        2,
                        null,
                        null,
                        null,
                        "2026-05-08T10:00:00Z",
                        null, null))));

        List<UserRate> savedRates = savedRates();
        UserRate friendsSingle = bySyncKey(savedRates, "sync-friends-single");
        UserRate insidePair = bySyncKey(savedRates, "sync-inside-pair");
        UserRate wrongPairSocial = bySyncKey(savedRates, "sync-wrong-pair-social");

        assertThat(friendsSingle.getMode()).isEqualTo("single");
        assertThat(friendsSingle.getSocialContext()).isEqualTo("friends-in-common");
        assertThat(friendsSingle.getBridgeUserId()).isEqualTo("friend");
        assertThat(friendsSingle.getBridgeCount()).isEqualTo(2);
        assertThat(insidePair.getMode()).isEqualTo("pair");
        assertThat(insidePair.getSocialContext()).isEqualTo("separated-friends");
        assertThat(insidePair.getBridgeUserId()).isNull();
        assertThat(insidePair.getMutuallyRated()).isFalse();
        assertThat(insidePair.getAffinityScore()).isNotNull();
        assertThat(insidePair.getEvidenceConfidence()).isEqualTo(1d);
        assertThat(wrongPairSocial.getSocialContext()).isNull();
        assertThat(wrongPairSocial.getMutuallyRated()).isFalse();
        assertThat(wrongPairSocial.getAffinityScore()).isNotNull();
    }

    @Test
    void syncWritesViewerPairExclusionsToParentProjection() {
        Users owner = user("owner", "Owner", List.of("music"));
        Users first = user("u1", "First", List.of("music"));
        Users second = user("u2", "Second", List.of("music"));
        UserRate projectedRate = pairRate("projected", "owner", "u1", "u2", 8, "separated-friends");
        UserRatesService service = syncService("owner",
                Map.of("owner", owner, "u1", first, "u2", second),
                List.of());
        when(userRatesRepository.findBySyncKey("sync-pair")).thenReturn(Optional.empty());
        when(userRatesRepository.findHomeGameRateProjectionsByOwnerUserIdIn(anyCollection()))
                .thenReturn(List.of(projectedRate));

        service.sync(new UserRatesSyncRequestDto(List.of(new UserRateRecordDto(
                "sync-pair",
                "u1",
                "u2",
                8,
                "pair",
                "2026-05-08T10:00:00Z",
                "2026-05-08T10:01:00Z",
                "owner",
                null,
                "given",
                "separated-friends",
                null,
                2,
                null,
                null,
                null,
                "2026-05-08T10:00:00Z",
                null, null))));

        ArgumentCaptor<org.springframework.data.mongodb.core.query.Query> queryCaptor =
                ArgumentCaptor.forClass(org.springframework.data.mongodb.core.query.Query.class);
        ArgumentCaptor<org.springframework.data.mongodb.core.query.Update> updateCaptor =
                ArgumentCaptor.forClass(org.springframework.data.mongodb.core.query.Update.class);
        verify(mongoTemplate, atLeastOnce()).updateFirst(
                queryCaptor.capture(),
                updateCaptor.capture(),
                eq(Users.class));

        int projectionUpdateIndex = -1;
        for (int index = 0; index < updateCaptor.getAllValues().size(); index += 1) {
            org.bson.Document setFields = (org.bson.Document) updateCaptor.getAllValues()
                    .get(index)
                    .getUpdateObject()
                    .get("$set");
            if (setFields != null && setFields.containsKey("homeGameRatedPairKeys")) {
                projectionUpdateIndex = index;
                assertThat(setFields.getList("homeGameRatedUserIds", String.class))
                        .containsExactly("u1", "u2");
                assertThat(setFields.getList("homeGameRatedPairKeys", String.class))
                        .containsExactly("u1:u2");
                assertThat(setFields.getInteger("homeGameRateProjectionVersion"))
                        .isEqualTo(HomeUserProfileService.HOME_GAME_RATE_PROJECTION_VERSION);
            }
        }
        assertThat(projectionUpdateIndex).isNotNegative();
        assertThat(queryCaptor.getAllValues().get(projectionUpdateIndex).getQueryObject().getString("userId"))
                .isEqualTo("owner");
        @SuppressWarnings("unchecked")
        ArgumentCaptor<Collection<String>> evictedUserIdsCaptor =
                ArgumentCaptor.forClass(Collection.class);
        verify(homeUserProfileService).evictUserReadCaches(evictedUserIdsCaptor.capture());
        assertThat(evictedUserIdsCaptor.getValue()).contains("owner", "u1", "u2");
    }

    @Test
    void pairBatchUsesEarlierSingleVotesAndReplacesOnlyTheEditedVotersScore() {
        var earlier = singleRate("a-single", "a", "b", 9);
        var previous = pairRate("first", "x", "a", "b", 4, null);
        var changed = pairRate("first", "x", "a", "b", 8, null);
        var second = pairRate("second", "y", "b", "a", 6, null);
        when(mongoTemplate.bulkOps(BulkOperations.BulkMode.ORDERED, UserRate.class)).thenReturn(rateWrites);
        PairRatingProjectionService.saveBatch(mongoTemplate, List.of(changed, second),
                List.of(earlier, previous, changed, second));
        assertThat(savedRates()).hasSize(3).last().satisfies(summary -> {
            assertThat(summary.getId()).isEqualTo("pair-average:a:b");
            assertThat(summary.getRatedUserIds()).containsExactly("a");
            assertThat(summary.getVoteCount()).isEqualTo(2);
            assertThat(summary.getScoreReceived()).isEqualTo(7);
        });
    }

    @Test
    void receivedSuggestionsAverageTheOriginalVotesBeforePagingAndDisappearOnlyForTheViewerWhoRated() {
        var users = Map.of("a", user("a", "A", List.of()), "b", user("b", "B", List.of()),
                "x", user("x", "X", List.of()), "y", user("y", "Y", List.of()));
        var first = pairRate("first", "x", "a", "b", 6, "separated-friends");
        var second = pairRate("second", "y", "b", "a", 8, "separated-friends");
        first.setRatingSnapshots(Map.of("x", new UserRate.RatingSnapshot(1, "dating-pair",
                Map.of("chemistry", 3d, "interests", 7d, "values", 8d, "compatibility", 6d), 6d)));
        second.setRatingSnapshots(Map.of("y", new UserRate.RatingSnapshot(1, "dating-pair",
                Map.of("chemistry", 8d, "interests", 8d, "values", 9d, "compatibility", 7d), 8d)));
        var records = new ArrayList<>(List.of(first, second));
        var service = queryService(users, records);
        var summary = PairRatingProjectionService.aggregate("a:b", records);
        records.add(summary);
        var page = service.queryActivityRatePage("a", "pair", "received", "happenedAt", "desc", "recent",
                true, null, 1, null, null);
        assertThat(page.total()).isOne();
        assertThat(page.nextCursor()).isNull();
        var suggestion = page.items().getFirst();
        assertThat(suggestion.userId()).isEqualTo("b");
        assertThat(suggestion.secondaryUserId()).isNull();
        assertThat(suggestion.bridgeUserId()).isEqualTo("x");
        assertThat(suggestion.bridgeCount()).isEqualTo(2);
        assertThat(suggestion.scoreGiven()).isZero();
        assertThat(suggestion.scoreReceived()).isEqualTo(7d);
        assertThat(suggestion.ratingSnapshot().criteria()).containsExactlyInAnyOrderEntriesOf(
                Map.of("chemistry", 5.5d, "interests", 7.5d, "values", 8.5d, "compatibility", 6.5d));

        // A later scalar-only vote changes the overall mean, without erasing any detail.
        records.add(pairRate("third", "z", "a", "b", 10, null));
        var written = PairRatingProjectionService.aggregate("a:b", records);
        assertThat(written.getVoteCount()).isEqualTo(3);
        assertThat(written.getDetailedVoteCount()).isEqualTo(2);
        records.remove(summary);
        records.add(written);
        var updated = service.queryRateItemsByUser("a").getFirst();
        assertThat(updated.id()).isEqualTo(suggestion.id());
        assertThat(updated.scoreReceived()).isEqualTo(8d);
        assertThat(updated.ratingSnapshot()).isEqualTo(suggestion.ratingSnapshot());
        assertThat(first.getScoreGiven()).isEqualTo(6d);
        assertThat(second.getScoreGiven()).isEqualTo(8d);

        var own = singleRate("game-card:a:b", "a", "b", 9);
        own.setRatingSnapshots(Map.of("a", new UserRate.RatingSnapshot(1, "dating-pair",
                Map.of("chemistry", 9d, "interests", 9d, "values", 9d, "compatibility", 9d), 9d)));
        records.add(own);
        var answered = PairRatingProjectionService.aggregate("a:b", records);
        assertThat(answered.getRatedUserIds()).containsExactly("a");
        assertThat(answered.getScoreReceived()).isEqualTo(8d);
        records.remove(written);
        records.add(answered);
        assertThat(service.queryRateItemsByUser("a")).singleElement().satisfies(item -> {
            assertThat(item.mode()).isEqualTo("individual");
            assertThat(item.direction()).isEqualTo("given");
            assertThat(item.ratingDomain()).isEqualTo("dating-pair");
            assertThat(item.ratingSnapshot().average()).isEqualTo(9d);
        });
        assertThat(service.queryRateItemsByUser("b")).anyMatch(item -> "pair".equals(item.mode())
                && "a".equals(item.userId()) && item.scoreReceived() == 8d);
        assertThat(service.queryRateItemsByUser("x")).singleElement().satisfies(item -> {
            assertThat(item.mode()).isEqualTo("pair");
            assertThat(item.direction()).isEqualTo("given");
            assertThat(item.scoreGiven()).isEqualTo(6d);
        });
    }

    @Test
    void activityRatePageHidesPairWhenAnyParticipantIsBlockedOrInactive() {
        Users owner = user("owner", "Owner", List.of("music"));
        Users visibleUser = user("u1", "Visible", List.of("music"));
        Users hiddenUser = user("u2", "Hidden", List.of("music"));
        hiddenUser.setProfileStatus("blocked");
        Map<String, Users> usersById = Map.of(
                "owner", owner,
                "u1", visibleUser,
                "u2", hiddenUser);

        UserRate pair = pairRate("pair", "owner", "u1", "u2", 8, null);
        UserRatesService service = queryService(usersById, List.of(pair));

        ActivityRatePageResponseDto page = service.queryActivityRatePage(
                "owner",
                "pair",
                "given",
                "happenedAt",
                "desc",
                null,
                false,
                null,
                20,
                null,
                null);

        assertThat(page.items()).isEmpty();
        assertThat(page.total()).isZero();
    }

    @Test
    void firstPageCountsAllVisibleFiltersAndContinuationOmitsTheSnapshot() {
        var users = Map.of("a", user("a", "Alice", List.of()), "b", user("b", "Bob", List.of()),
                "c", user("c", "Carol", List.of()), "d", user("d", "Dan", List.of()));
        var service = queryService(users, List.of(
                singleStoredRate("first", "a", "b", 7, 9, "2026-05-08T11:00:00Z"),
                singleStoredRate("second", "a", "c", 6, 8, "2026-05-08T10:00:00Z"),
                singleStoredRate("given", "a", "d", 9, 0, "2026-05-08T09:00:00Z")));

        var page = service.queryActivityRatePage("a", "single", "mutual", "date", "desc", "recent",
                false, null, 1, null, null);
        assertThat(page.items()).hasSize(1);
        assertThat(page.rateCounters().regular()).containsEntry("individual-mutual", 2)
                .containsEntry("individual-given", 1);
        assertThat(page.nextCursor()).isNotBlank();
        var next = service.queryActivityRatePage("a", "single", "mutual", "date", "desc", "recent",
                false, page.nextCursor(), 1, null, null);
        assertThat(next.items()).hasSize(1).doesNotContainAnyElementsOf(page.items());
        assertThat(next.rateCounters()).isNull();
    }

    @Test
    void activityRateRelevanceSortUsesHarmonicMutualScore() {
        Users owner = user("owner", "Owner", List.of("music"));
        Users balancedUser = user("balanced", "Balanced", List.of("music"));
        Users imbalancedUser = user("imbalanced", "Imbalanced", List.of("music"));
        Map<String, Users> usersById = Map.of(
                "owner", owner,
                "balanced", balancedUser,
                "imbalanced", imbalancedUser);

        UserRate balanced = singleStoredRate("balanced-rate", "owner", "balanced", 5, 5, "2026-05-08T10:00:00Z");
        UserRate imbalanced = singleStoredRate("imbalanced-rate", "owner", "imbalanced", 9, 1, "2026-05-08T11:00:00Z");
        UserRatesService service = queryService(usersById, List.of(imbalanced, balanced));

        ActivityRatePageResponseDto page = service.queryActivityRatePage(
                "owner",
                "single",
                "mutual",
                "relevance",
                null,
                "relevant",
                false,
                null,
                20,
                null,
                null);

        assertThat(page.items()).extracting(item -> item.id())
                .containsExactly("balanced-rate", "imbalanced-rate");
    }

    @Test
    void activityRateDistanceViewOrdersBucketsThenRelevanceThenExactDistance() {
        Users owner = user("owner", "Owner", List.of("music"));
        Users nearLowUser = user("near-low-user", "Near Low", List.of("music"));
        Users nearHighUser = user("near-high-user", "Near High", List.of("music"));
        Users farHighUser = user("far-high-user", "Far High", List.of("music"));
        Map<String, Users> usersById = Map.of(
                "owner", owner,
                "near-low-user", nearLowUser,
                "near-high-user", nearHighUser,
                "far-high-user", farHighUser);

        UserRate nearLow = singleStoredRate("z-near-low", "owner", "near-low-user", 4, 0, "2026-05-08T10:00:00Z");
        nearLow.setDistanceMetersExact(2_000);
        UserRate nearHigh = singleStoredRate("a-near-high", "owner", "near-high-user", 9, 0, "2026-05-08T09:00:00Z");
        nearHigh.setDistanceMetersExact(4_000);
        UserRate farHigh = singleStoredRate("far-high", "owner", "far-high-user", 10, 0, "2026-05-08T11:00:00Z");
        farHigh.setDistanceMetersExact(5_000);
        UserRatesService service = queryService(usersById, List.of(nearLow, farHigh, nearHigh));

        ActivityRatePageResponseDto page = service.queryActivityRatePage(
                "owner",
                "single",
                "given",
                "distance",
                null,
                "relevant",
                false,
                null,
                20,
                null,
                null);

        assertThat(page.items()).extracting(item -> item.id())
                .containsExactly("a-near-high", "z-near-low", "far-high");
        assertThat(page.items()).extracting(item -> item.distanceMetersExact())
                .containsExactly(4_000, 2_000, 5_000);
    }

    @Test
    void campaignRatingsUseStoredPeopleProjectionAndFilterSelectedCampaign() {
        Users viewer = user("u1", "Member", List.of());
        Users organizer = user("u2", "Organizer", List.of());
        UserRate first = singleRate("campaign-a-interest", "u1", "u2", 6);
        first.setCampaignId("campaign-a");
        UserRate second = singleRate("campaign-b-interest", "u1", "u2", 10);
        second.setCampaignId("campaign-b");
        UserRate reply = singleRate("campaign-a-reply", "u2", "u1", 8);
        reply.setCampaignId("campaign-a");
        var service = queryService(Map.of("u1", viewer, "u2", organizer), List.of(first, second, reply));
        UserRate summaryRate = singleRate("campaign-average:u1:u2", "u1", "u2", 8);
        summaryRate.setScoreReceived(8);
        when(userAffinityEdgeService.ratingSummaries("u1")).thenReturn(List.of(
                new com.raxim.myscoutee.domain.affinity.document.CampaignRatingSummary("u1:u2", "u1", "u2", summaryRate, 1)));
        when(userRatesRepository.findRelevantInCampaign("u1", "campaign-a")).thenReturn(List.of(first, reply));
        var aggregate = service.queryActivityRatePage("u1", "single", "mutual", "happenedAt", "desc", "recent", false, null, 10, null, null);
        assertThat(aggregate.items()).hasSize(1);
        assertThat(aggregate.items().getFirst().scoreGiven()).isEqualTo(8d);
        assertThat(aggregate.items().getFirst().scoreReceived()).isEqualTo(8d);
        assertThat(aggregate.items().getFirst().campaignId()).isNull();
        var selected = service.queryActivityRatePage("u1", "single", "mutual", "happenedAt", "desc", "recent", false, null, 10, null, null, "campaign-a");
        assertThat(selected.items()).hasSize(1);
        assertThat(selected.items().getFirst().scoreGiven()).isEqualTo(6d);
        assertThat(selected.items().getFirst().campaignId()).isEqualTo("campaign-a");
    }

    private UserRatesService syncService(String actorId, Map<String, Users> usersById, List<UserRate> contextRates) {
        AffinityConfig config = AffinityConfig.defaults();
        config.setProfileRules(List.of());
        config.setImpressionRules(List.of());
        when(affinityConfigsRepository.findFirstByKeyAndActiveTrueOrderByVersionDesc("default")).thenReturn(Optional.of(config));
        when(userRatesRepository.findRelevantByUserIds(anyList())).thenReturn(contextRates);
        when(userExperienceProfilesRepository.findByUserIdIn(anyCollection())).thenReturn(List.of());
        when(mongoTemplate.bulkOps(BulkOperations.BulkMode.ORDERED, UserRate.class)).thenReturn(rateWrites);
        stubUsers(usersById, actorId);
        AffinityCalculationService affinityCalculationService = new AffinityCalculationService(
                affinityConfigsRepository,
                new com.raxim.myscoutee.domain.accounts.service.ProfileDirectoryService(usersRepository, null),
                userRatesRepository,
                new com.raxim.myscoutee.domain.accounts.service.ExperienceDirectoryService(userExperienceProfilesRepository), new com.raxim.myscoutee.domain.groups.service.GroupDirectoryService(org.mockito.Mockito.mock(com.raxim.myscoutee.domain.groups.repository.CommunityGroupsRepository.class), null));
        return campaignAware(new UserRatesService(
                userRatesRepository,
                ratingProfiles(),
                homeUserProfileService, homeUserProfileService, profileReadState(),
                affinityCalculationService,
                userAffinityEdgeService,
                mongoTemplate,
                adminTelemetryService,
                null,
                notificationOutboxService, org.mockito.Mockito.mock(com.raxim.myscoutee.domain.accounts.service.OrganizerFollowingService.class)), mongoTemplate);
    }

    private UserRatesService queryService(Map<String, Users> usersById, List<UserRate> records) {
        when(userRatesRepository.findActivityRates(anyString())).thenReturn(records);
        when(homeUserProfileService.activityRateVisible(any(Users.class))).thenAnswer(invocation -> {
            Users user = invocation.getArgument(0);
            return user != null && !"blocked".equals(user.getProfileStatus()) && !"inactive".equals(user.getProfileStatus());
        });
        stubUsers(usersById, null);
        return campaignAware(new UserRatesService(
                userRatesRepository,
                ratingProfiles(),
                homeUserProfileService, homeUserProfileService, profileReadState(),
                new AffinityCalculationService(
                        affinityConfigsRepository,
                        new com.raxim.myscoutee.domain.accounts.service.ProfileDirectoryService(usersRepository, null),
                        userRatesRepository,
                new com.raxim.myscoutee.domain.accounts.service.ExperienceDirectoryService(userExperienceProfilesRepository), new com.raxim.myscoutee.domain.groups.service.GroupDirectoryService(org.mockito.Mockito.mock(com.raxim.myscoutee.domain.groups.repository.CommunityGroupsRepository.class), null)),
                userAffinityEdgeService,
                mongoTemplate,
                adminTelemetryService, org.mockito.Mockito.mock(com.raxim.myscoutee.domain.accounts.service.OrganizerFollowingService.class)), mongoTemplate);
    }

    private void stubUsers(Map<String, Users> usersById, String actorId) {
        lenient().doCallRealMethod().when(homeUserProfileService).resolveRatingSession(org.mockito.ArgumentMatchers.nullable(String.class));
        when(homeUserProfileService.resolveCurrentUser(org.mockito.ArgumentMatchers.nullable(String.class))).thenAnswer(invocation ->
                usersById.get(actorId == null ? invocation.getArgument(0) : actorId));
        lenient().when(usersRepository.findByUserId(anyString())).thenAnswer(invocation ->
                Optional.ofNullable(usersById.get(invocation.getArgument(0))));
        when(usersRepository.findByUserIdIn(anyCollection())).thenAnswer(invocation -> {
            Collection<String> requestedIds = invocation.getArgument(0);
            return requestedIds.stream()
                    .map(usersById::get)
                    .filter(java.util.Objects::nonNull)
                    .toList();
        });
    }

    private UserRate singleSavedRate() {
        return savedRates().get(0);
    }

    @SuppressWarnings("unchecked")
    private List<UserRate> savedRates() {
        ArgumentCaptor<UserRate> ratesCaptor = ArgumentCaptor.forClass(UserRate.class);
        verify(rateWrites, atLeastOnce()).replaceOne(any(Query.class), ratesCaptor.capture(), any(FindAndReplaceOptions.class));
        verify(rateWrites).execute();
        return ratesCaptor.getAllValues();
    }

    private UserRate bySyncKey(List<UserRate> rates, String syncKey) {
        return rates.stream()
                .filter(rate -> syncKey.equals(rate.getSyncKey()))
                .findFirst()
                .orElseThrow();
    }

    private UserRate singleRate(String id, String ownerUserId, String relatedUserId, int scoreGiven) {
        UserRate rate = new UserRate();
        rate.setId(id);
        rate.setSyncKey(id);
        rate.setMode("single");
        rate.setOwnerUserId(ownerUserId);
        rate.setRelatedUserId(relatedUserId);
        rate.setScoreGiven(scoreGiven);
        rate.setUpdatedDate("2026-05-08T09:00:00Z");
        return rate;
    }

    private UserRate singleStoredRate(
            String id,
            String ownerUserId,
            String relatedUserId,
            int scoreGiven,
            int scoreReceived,
            String happenedAt) {
        UserRate rate = singleRate(id, ownerUserId, relatedUserId, scoreGiven);
        rate.setScoreReceived(scoreReceived);
        rate.setCreatedDate(happenedAt);
        rate.setUpdatedDate(happenedAt);
        return rate;
    }

    private UserRate pairRate(
            String id,
            String ownerUserId,
            String relatedUserId,
            String secondaryRelatedUserId,
            int scoreGiven,
            String socialContext) {
        UserRate rate = new UserRate();
        rate.setId(id);
        rate.setSyncKey(id);
        rate.setMode("pair");
        rate.setOwnerUserId(ownerUserId);
        rate.setRelatedUserId(relatedUserId);
        rate.setSecondaryRelatedUserId(secondaryRelatedUserId);
        rate.setScoreGiven(scoreGiven);
        rate.setSocialContext(socialContext);
        rate.setCreatedDate("2026-05-08T10:00:00Z");
        rate.setUpdatedDate("2026-05-08T10:01:00Z");
        return rate;
    }

    private Users user(String userId, String name, List<String> languages) {
        Users user = new Users();
        user.setId(userId);
        user.setName(name);
        user.setLanguages(languages);
        return user;
    }

    private static UserRatesService campaignAware(UserRatesService service, org.springframework.data.mongodb.core.MongoTemplate mongo) {
        var projections = new com.raxim.myscoutee.domain.accounts.service.AccountAffinityProjectionService(mongo, org.mockito.Mockito.mock(com.raxim.myscoutee.domain.accounts.repository.UsersRepository.class), null);
        org.springframework.test.util.ReflectionTestUtils.setField(service, "accountProjections", projections);
        var friendships = new com.raxim.myscoutee.domain.accounts.service.FriendshipFacts(org.mockito.Mockito.mock(com.raxim.myscoutee.domain.accounts.repository.UserFriendshipsRepository.class), null);
        org.springframework.test.util.ReflectionTestUtils.setField(friendships, "mongo", mongo);
        org.springframework.test.util.ReflectionTestUtils.setField(service, "friendships", friendships);
        org.springframework.test.util.ReflectionTestUtils.setField(service, "campaignCatalog",
                new com.raxim.myscoutee.domain.campaigns.service.CampaignCatalogService(mongo, org.mockito.Mockito.mock(com.raxim.myscoutee.domain.affinity.api.RatingDirectory.class)));
        return service;
    }

    private com.raxim.myscoutee.domain.accounts.api.ProfileReadState profileReadState() {
        return new com.raxim.myscoutee.domain.accounts.service.ProfileReadStateService(null, List.of(homeUserProfileService));
    }
}
