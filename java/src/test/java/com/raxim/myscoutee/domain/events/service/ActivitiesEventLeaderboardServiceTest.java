package com.raxim.myscoutee.domain.events.service;

import com.raxim.myscoutee.domain.affinity.service.AffinityRecomputeTaskService;

import static org.assertj.core.api.Assertions.assertThat;
import static org.assertj.core.api.Assertions.assertThatThrownBy;
import static org.mockito.ArgumentMatchers.any;
import static org.mockito.ArgumentMatchers.anyString;
import static org.mockito.Mockito.never;
import static org.mockito.Mockito.verify;
import static org.mockito.Mockito.when;

import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.Set;

import org.mockito.ArgumentCaptor;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.extension.ExtendWith;
import org.mockito.Mock;
import org.mockito.junit.jupiter.MockitoExtension;

import com.raxim.myscoutee.domain.events.document.ActivityEvent;
import com.raxim.myscoutee.domain.events.document.ActivityMingleRound;
import com.raxim.myscoutee.domain.events.document.ActivityMingleRound.TableAssignment;
import com.raxim.myscoutee.domain.events.document.ActivitySubEventGroup;
import com.raxim.myscoutee.domain.events.document.ActivitySubEventStageRuntime;
import com.raxim.myscoutee.domain.events.document.ActivitySubEventStageRuntime.GroupResourceMetricRecord;
import com.raxim.myscoutee.domain.events.document.EventLeaderboardEntry;
import com.raxim.myscoutee.domain.events.dto.EventLeaderboardDtos.EventLeaderboardEntryUpsertRequestDto;
import com.raxim.myscoutee.domain.events.dto.EventLeaderboardDtos.EventTournamentGroupUpsertRequestDto;
import com.raxim.myscoutee.domain.events.dto.EventLeaderboardDtos.EventTournamentGroupDeleteRequestDto;
import com.raxim.myscoutee.domain.events.dto.EventLeaderboardDtos.EventTournamentGroupsStateDto;
import com.raxim.myscoutee.domain.events.document.SubEventItem;
import com.raxim.myscoutee.common.dto.SharedDtos.ActivityMemberEntryDto;
import com.raxim.myscoutee.common.dto.SharedDtos.MingleConfigurationDto;
import com.raxim.myscoutee.common.dto.SharedDtos.SubEventGroupItemDto;
import com.raxim.myscoutee.common.dto.SharedDtos.SubEventDefinitionDto;
import com.raxim.myscoutee.domain.events.repository.ActivityEventsRepository;
import com.raxim.myscoutee.domain.events.repository.ActivityMingleRoundsRepository;
import com.raxim.myscoutee.domain.events.repository.ActivitySubEventGroupsRepository;
import com.raxim.myscoutee.domain.events.repository.ActivitySubEventStageRuntimeRepository;
import com.raxim.myscoutee.domain.events.repository.EventLeaderboardEntriesRepository;
import com.raxim.myscoutee.domain.access.security.AccessControlService;
import com.raxim.myscoutee.domain.events.service.ActivitiesMembersService.StoredMemberState;

@ExtendWith(MockitoExtension.class)
@org.junit.jupiter.api.Tag("standard")
class ActivitiesEventLeaderboardServiceTest {
    @Mock
    private ActivityEventsRepository activityEventsRepository;
    @Mock
    private ActivitySubEventGroupsRepository activitySubEventGroupsRepository;
    @Mock
    private ActivitySubEventStageRuntimeRepository activitySubEventStageRuntimeRepository;
    @Mock
    private ActivityMingleRoundsRepository activityMingleRoundsRepository;
    @Mock
    private EventLeaderboardEntriesRepository eventLeaderboardEntriesRepository;
    @Mock
    private ActivitiesMembersService activitiesMembersService;
    @Mock
    private AccessControlService accessControlService;
    @Mock
    private AffinityRecomputeTaskService affinityRecomputeTaskService;

    @Test
    void materializeGeneratedGroupsReturnsGeneratedSubEventGroupsWithoutPersistingThem() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);

        ActivityEvent firstRecord = eventRecord("event-1", "first");
        ActivityEvent secondRecord = eventRecord("event-1", "second");
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(firstRecord, secondRecord));

        List<SubEventGroupItemDto> groups = service.materializeGeneratedGroups("event-1", "sub-1");

        assertThat(groups).extracting(SubEventGroupItemDto::id)
                .containsExactly("sub-1:group:1", "sub-1:group:2");

        verify(activityEventsRepository, never()).saveAll(any());
    }

    @Test
    void generatedGroupCountDropsImpossibleExactRemainderButKeepsValidPartialGroup() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);

        ActivityEvent exactRemainder = eventRecord("event-exact", "canonical");
        exactRemainder.setCapacityMax(61);
        exactRemainder.setSubEvents(List.of(subEventForCapacity("stage-exact", 61, 3, 3)));
        ActivityEvent validPartial = eventRecord("event-partial", "canonical");
        validPartial.setCapacityMax(62);
        validPartial.setSubEvents(List.of(subEventForCapacity("stage-partial", 62, 2, 3)));
        when(activityEventsRepository.findBySourceId("event-exact")).thenReturn(List.of(exactRemainder));
        when(activityEventsRepository.findBySourceId("event-partial")).thenReturn(List.of(validPartial));

        assertThat(service.materializeGeneratedGroups("event-exact", "stage-exact")).hasSize(20);
        assertThat(service.materializeGeneratedGroups("event-partial", "stage-partial")).hasSize(21);
    }

    @Test
    void tournamentGroupsDeriveStagesAndGroupsFromEditorDefinitions() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        ActivityEvent record = eventRecord("event-1", "canonical");
        record.setSubEvents(List.of());
        record.setSubEventDefinitions(List.of(new SubEventDefinitionDto(
                "stage-1", "Opening round", "Saved definition", "After previous",
                0, 30, "Arena", 2, 4, "Score", 1, false, null, 2, 8, null)));
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(record));

        EventTournamentGroupsStateDto state = service.queryTournamentGroups("host", "event-1");

        assertThat(state.stages()).singleElement().satisfies(stage -> {
            assertThat(stage.subEventId()).isEqualTo("stage-1");
            assertThat(stage.groups()).hasSize(2);
        });
    }

    @Test
    void mingleGroupsProjectPlannedRoundsAndOnlyExposeTablesForStartedRounds() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        service.setActivityMingleRoundsRepository(activityMingleRoundsRepository);

        ActivityEvent record = eventRecord("event-1", "canonical");
        record.setMode("Mingle");
        record.setSubEvents(List.of());
        record.setMingleConfiguration(new MingleConfigurationDto(4, 3, 20, 5, true));
        record.setCapacityMax(8);
        ActivityMingleRound firstRound = new ActivityMingleRound();
        firstRound.setEventId("event-1");
        firstRound.setRoundNumber(1);
        firstRound.setTables(List.of(
                new TableAssignment(1, List.of("u1", "u2", "u3", "u4")),
                new TableAssignment(2, List.of("u5", "u6", "u7", "u8"))));
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(record));
        when(activityMingleRoundsRepository.findByEventIdAndRoundNumber("event-1", 1))
                .thenReturn(Optional.of(firstRound));

        EventTournamentGroupsStateDto state = service.queryTournamentGroups("host", "event-1");

        assertThat(state.stages()).hasSize(3);
        assertThat(state.stages().getFirst()).satisfies(round -> {
            assertThat(round.subEventId()).isEqualTo("mingle-round-1");
            assertThat(round.groups()).extracting(group -> group.name())
                    .containsExactly("Table 1", "Table 2");
        });
        assertThat(state.stages().get(1).groups()).isEmpty();
        assertThat(state.stages().get(2).groups()).isEmpty();
    }

    @Test
    void persistedManualGroupOverridesGeneratedGroupWithTheSameId() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        ActivityEvent record = eventRecord("event-1", "canonical");
        ActivitySubEventStageRuntime runtime = new ActivitySubEventStageRuntime();
        runtime.setId("runtime-1");
        runtime.setOwnerId("event-1");
        runtime.setSubEventId("sub-1");
        ActivitySubEventGroup manualGroup = new ActivitySubEventGroup();
        manualGroup.setOwnerId("runtime-1");
        manualGroup.setGroupId("sub-1:group:1");
        manualGroup.setName("Seeded Group A");
        manualGroup.setCapacityMin(2);
        manualGroup.setCapacityMax(2);
        manualGroup.setStatus("A");
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(record));
        when(activitySubEventStageRuntimeRepository.findByOwnerIdAndSubEventId("event-1", "sub-1"))
                .thenReturn(java.util.Optional.of(runtime));
        when(activitySubEventGroupsRepository.findByOwnerIdAndStatusNot("runtime-1", "D"))
                .thenReturn(List.of(manualGroup));

        var groups = service.queryTournamentStageGroups("event-1", null, "sub-1");

        assertThat(groups).hasSize(2);
        assertThat(groups.getFirst()).satisfies(group -> {
            assertThat(group.id()).isEqualTo("sub-1:group:1");
            assertThat(group.name()).isEqualTo("Seeded Group A");
            assertThat(group.source()).isEqualTo("manual");
        });
    }

    @Test
    void tournamentStageGroupsUseGroupChannelOwnerForAcceptedAndPendingMembers() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        ActivityEvent record = eventRecord("event-1", "canonical");
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(record));
        when(activitiesMembersService.buildBatchOwnerSnapshots(
                "event",
                List.of(
                        "random-room:event-1:sub-1:sub-1:group:1",
                        "random-room:event-1:sub-1:sub-1:group:2")))
                .thenReturn(Map.of());
        String groupOwnerId = "event-1:sub-1:sub-1:group:1";
        when(activitiesMembersService.buildBatchOwnerSnapshots(
                "group",
                List.of(groupOwnerId, "event-1:sub-1:sub-1:group:2")))
                .thenReturn(Map.of(groupOwnerId, new ActivitiesMembersService.OwnerMembersSnapshot(
                        "group",
                        groupOwnerId,
                        List.of(),
                        List.of("accepted-member"),
                        List.of("accepted-member"),
                        List.of("pending-member"),
                        List.of(),
                        List.of(),
                        Set.of(),
                        4)));

        var groups = service.queryTournamentStageGroups("event-1", null, "sub-1");

        assertThat(groups).hasSize(2);
        assertThat(groups.getFirst()).satisfies(group -> {
            assertThat(group.membersAccepted()).isEqualTo(1);
            assertThat(group.membersPending()).isEqualTo(1);
            assertThat(group.memberOwnerType()).isEqualTo("group");
            assertThat(group.memberOwnerId()).isEqualTo(groupOwnerId);
        });
    }

    @Test
    void tournamentStageGroupsExposeMaterializedRandomRoomMembershipScope() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        ActivityEvent record = eventRecord("event-1", "canonical");
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(record));
        String roomOwnerId = "random-room:event-1:sub-1:sub-1:group:1";
        when(activitiesMembersService.buildBatchOwnerSnapshots(
                "event",
                List.of(roomOwnerId, "random-room:event-1:sub-1:sub-1:group:2")))
                .thenReturn(Map.of(roomOwnerId, new ActivitiesMembersService.OwnerMembersSnapshot(
                        "event",
                        roomOwnerId,
                        List.of(),
                        List.of("member-a", "member-b"),
                        List.of("member-a", "member-b"),
                        List.of(),
                        List.of(),
                        List.of(),
                        Set.of(),
                        2)));

        var groups = service.queryTournamentStageGroups("event-1", null, "sub-1");

        assertThat(groups.getFirst()).satisfies(group -> {
            assertThat(group.membersAccepted()).isEqualTo(2);
            assertThat(group.membersPending()).isZero();
            assertThat(group.memberOwnerType()).isEqualTo("event");
            assertThat(group.memberOwnerId()).isEqualTo(roomOwnerId);
        });
    }

    @Test
    void tournamentStageGroupsReturnPersistedRuntimeResourceMetrics() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        ActivityEvent record = eventRecord("event-1", "canonical");
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(record));
        ActivitySubEventStageRuntime runtime = new ActivitySubEventStageRuntime();
        runtime.setOwnerId("event-1");
        runtime.setSubEventId("sub-1");
        runtime.setGroupResourceMetricsByAssetOwnerId(Map.of(
                "sub-1:group:1",
                Map.of(
                        "owner-1", Map.of("Transport", new GroupResourceMetricRecord(1, 2, 0, 4)),
                        "owner-2", Map.of("Transport", new GroupResourceMetricRecord(2, 1, 1, 3)))));
        when(activitySubEventStageRuntimeRepository.findByOwnerIdAndSubEventId("event-1", "sub-1"))
                .thenReturn(java.util.Optional.of(runtime));

        var groups = service.queryTournamentStageGroups("event-1", null, "sub-1");

        assertThat(groups.getFirst().resourceMetricsByType().get("Transport")).satisfies(metric -> {
            assertThat(metric.accepted()).isEqualTo(3);
            assertThat(metric.pending()).isEqualTo(3);
            assertThat(metric.capacityMin()).isEqualTo(1);
            assertThat(metric.capacityMax()).isEqualTo(7);
        });
        assertThat(groups.get(1).resourceMetricsByType()).isEmpty();
    }

    @Test
    void tournamentStageGroupsKeepResourceMetricsIndependentOfReadMarkers() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        ActivityEvent record = eventRecord("event-1", "canonical");
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(record));
        ActivitySubEventStageRuntime runtime = new ActivitySubEventStageRuntime();
        runtime.setOwnerId("event-1");
        runtime.setSubEventId("sub-1");
        runtime.setGroupResourceMetricsByAssetOwnerId(Map.of(
                "sub-1:group:1",
                Map.of("owner-1", Map.of(
                        "Transport", new GroupResourceMetricRecord(0, 2, 0, 4),
                        "Accommodation", new GroupResourceMetricRecord(0, 1, 0, 3)))));
        runtime.setGroupResourceReadAtByUserId(Map.of(
                "sub-1:group:1",
                Map.of("u1", Map.of("Accommodation", "2026-08-30T00:00:00Z"))));
        when(activitySubEventStageRuntimeRepository.findByOwnerIdAndSubEventId("event-1", "sub-1"))
                .thenReturn(java.util.Optional.of(runtime));

        var u1Groups = service.queryTournamentStageGroups("event-1", null, "sub-1", "u1");
        var u2Groups = service.queryTournamentStageGroups("event-1", null, "sub-1", "u2");

        assertThat(u1Groups.getFirst().resourceMetricsByType().get("Transport").pending()).isEqualTo(2);
        assertThat(u1Groups.getFirst().resourceMetricsByType().get("Accommodation").pending()).isEqualTo(1);
        assertThat(u2Groups.getFirst().resourceMetricsByType().get("Accommodation").pending()).isEqualTo(1);
    }

    @Test
    void upsertEntryRejectsDeniedActorBeforeSavingEntry() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        when(accessControlService.canCurrentActorSubmitLeaderboardEntry("member-1", "event-1")).thenReturn(false);

        assertThatThrownBy(() -> service.upsertEntry(new EventLeaderboardEntryUpsertRequestDto(
                "member-1",
                "event-1",
                "sub-1",
                "group-1",
                "Score",
                "member-1",
                10,
                "note",
                null,
                null,
                null,
                null)))
                .hasMessageContaining("leaderboard entry");

        verify(eventLeaderboardEntriesRepository, never()).save(any(EventLeaderboardEntry.class));
    }

    @Test
    void upsertEntrySignalsScheduledTournamentInputChange() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        service.setAffinityRecomputeTaskService(affinityRecomputeTaskService);
        when(accessControlService.canCurrentActorSubmitLeaderboardEntry("member-1", "event-1"))
                .thenReturn(true);
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of());

        service.upsertEntry(new EventLeaderboardEntryUpsertRequestDto(
                "member-1",
                "event-1",
                "sub-1",
                "group-1",
                "Score",
                "member-1",
                10,
                "note",
                null,
                null,
                null,
                null));

        verify(affinityRecomputeTaskService).enqueueEventChanged("event-1", "member-1");
    }

    @Test
    void virtualSlotLeaderboardUsesParentDefinitionAndKeepsEntriesScopedToSlot() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        String slotId = "event-1:slot:slot-1:2026-06-15T13:30:00Z";
        ActivityEvent parent = eventRecord("event-1", "canonical");
        EventLeaderboardEntry existingEntry = new EventLeaderboardEntry();
        existingEntry.setId("entry-1");
        existingEntry.setEventId(slotId);
        existingEntry.setSubEventId("sub-1");
        existingEntry.setGroupId("sub-1:group:1");
        existingEntry.setEntryType("score");
        existingEntry.setMemberId("sub-1:group:1-member-1");
        existingEntry.setScoreValue(7);
        existingEntry.setCreatedAtIso("2026-07-22T17:24:59Z");
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(parent));
        when(eventLeaderboardEntriesRepository.findByEventIdAndSubEventId(slotId, "sub-1"))
                .thenReturn(List.of(existingEntry));
        when(activitiesMembersService.queryMembers(
                anyString(), anyString(), any(Boolean.class), anyString(), anyString()))
                .thenReturn(List.of());

        var state = service.queryState(slotId, "sub-1");

        assertThat(state.eventId()).isEqualTo(slotId);
        assertThat(state.groups()).hasSize(2);
        assertThat(state.groups().getFirst().scoreRows()).hasSize(4);
        assertThat(state.groups().getFirst().scoreRows().getFirst()).satisfies(row -> {
            assertThat(row.memberId()).isEqualTo("sub-1:group:1-member-1");
            assertThat(row.memberName()).isEqualTo("-----");
            assertThat(row.total()).isEqualTo(7);
            assertThat(row.updates()).isEqualTo(1);
        });
        verify(activityEventsRepository).findBySourceId("event-1");
        verify(activityEventsRepository, never()).findBySourceId(slotId);
    }

    @Test
    void scheduledRoundUsesItsOwnRoomAndScoresWithoutAViewer() {
        var service = new ActivitiesEventLeaderboardService(activityEventsRepository, activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository, eventLeaderboardEntriesRepository, activitiesMembersService, accessControlService);
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(eventRecord("event-1", "canonical")));
        String group = "sub-1:group:1";
        for (String winner : List.of("nova", "riley")) {
            String owner = "event-1:slot:" + winner;
            var score = new EventLeaderboardEntry();
            score.setId("score-" + winner);
            score.setEventId(owner);
            score.setSubEventId("sub-1");
            score.setGroupId(group);
            score.setEntryType("score");
            score.setMemberId(winner);
            score.setScoreValue(7);
            score.setCreatedAtIso("2026-07-22T17:24:59Z");
            when(eventLeaderboardEntriesRepository.findByEventIdAndSubEventId(owner, "sub-1")).thenReturn(List.of(score));
            when(activitiesMembersService.tournamentMembers(org.mockito.ArgumentMatchers.eq(owner), any(), any(),
                    org.mockito.ArgumentMatchers.eq(true))).thenReturn(Map.of(group, Map.of(
                            "nova", new StoredMemberState("accepted", "Nova"),
                            "riley", new StoredMemberState("accepted", "Riley"))));

            var round = service.queryTournamentState(owner, "sub-1");
            assertThat(round.groups().getFirst().advancingMemberIds()).containsExactly(winner);
            assertThat(round.groups().getFirst().members()).hasSize(2);
        }
        verify(activitiesMembersService, never()).queryMembers(anyString(), anyString(), any(Boolean.class), anyString(), anyString());
    }

    @Test
    void leaderboardKeepsAcceptedMembersBeforeCapacityPlaceholders() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        ActivityEvent event = eventRecord("event-1", "canonical");
        String roomOwnerId = "random-room:event-1:sub-1:sub-1:group:1";
        EventLeaderboardEntry placeholderScore = new EventLeaderboardEntry();
        placeholderScore.setId("placeholder-score");
        placeholderScore.setEventId("event-1");
        placeholderScore.setSubEventId("sub-1");
        placeholderScore.setGroupId("sub-1:group:1");
        placeholderScore.setEntryType("score");
        placeholderScore.setMemberId("sub-1:group:1-member-1");
        placeholderScore.setScoreValue(41);
        placeholderScore.setCreatedAtIso("2026-07-22T17:24:59Z");
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(event));
        when(eventLeaderboardEntriesRepository.findByEventIdAndSubEventId("event-1", "sub-1"))
                .thenReturn(List.of(placeholderScore));
        when(activitiesMembersService.queryMembers("event", roomOwnerId, false, "event-1", "sub-1"))
                .thenReturn(List.of(activityMember("accepted-user", "accepted")));

        var state = service.queryState("event-1", "sub-1");

        assertThat(state.groups().getFirst().members())
                .extracting(member -> member.memberName())
                .containsExactly("accepted-user", "-----", "-----", "-----");
        assertThat(state.groups().getFirst().scoreRows())
                .extracting(row -> row.memberName())
                .containsExactly("accepted-user", "-----", "-----", "-----");
        assertThat(state.groups().getFirst().advancingMemberIds())
                .containsExactly("accepted-user");
    }

    @Test
    void leaderboardDoesNotAdvanceEntryOnlyOutsiderInsteadOfAcceptedGroupMember() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        ActivityEvent event = eventRecord("event-1", "canonical");
        String roomOwnerId = "random-room:event-1:sub-1:sub-1:group:1";
        EventLeaderboardEntry outsiderScore = scoreEntry("outsider-score", "outsider", 100);
        EventLeaderboardEntry acceptedScore = scoreEntry("accepted-score", "accepted-user", 1);
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(event));
        when(eventLeaderboardEntriesRepository.findByEventIdAndSubEventId("event-1", "sub-1"))
                .thenReturn(List.of(outsiderScore, acceptedScore));
        when(activitiesMembersService.queryMembers("event", roomOwnerId, false, "event-1", "sub-1"))
                .thenReturn(List.of(activityMember("accepted-user", "accepted")));

        var state = service.queryState("event-1", "sub-1");

        assertThat(state.groups().getFirst().advancingMemberIds())
                .containsExactly("accepted-user");
        assertThat(state.groups().getFirst().scoreRows())
                .extracting(row -> row.memberId())
                .contains("accepted-user")
                .doesNotContain("outsider");
    }

    @Test
    void leaderboardMergesLegacyRawGroupOwnerWithoutTrustingEntryOnlyOutsiders() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        ActivityEvent event = eventRecord("event-1", "canonical");
        String canonicalOwnerId = "event-1:sub-1:sub-1:group:1";
        String roomOwnerId = "random-room:event-1:sub-1:sub-1:group:1";
        EventLeaderboardEntry legacyMemberScore = scoreEntry("legacy-score", "legacy-member", 7);
        EventLeaderboardEntry outsiderScore = scoreEntry("outsider-score", "outsider", 100);
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(event));
        when(eventLeaderboardEntriesRepository.findByEventIdAndSubEventId("event-1", "sub-1"))
                .thenReturn(List.of(outsiderScore, legacyMemberScore));
        when(activitiesMembersService.queryMembers("event", roomOwnerId, false, "event-1", "sub-1"))
                .thenReturn(List.of());
        when(activitiesMembersService.queryMembers("group", canonicalOwnerId)).thenReturn(List.of());
        when(activitiesMembersService.queryMembers("group", "sub-1:group:1"))
                .thenReturn(List.of(activityMember("legacy-member", "accepted")));

        var state = service.queryState("event-1", "sub-1");

        assertThat(state.groups().getFirst().advancingMemberIds())
                .containsExactly("legacy-member");
        assertThat(state.groups().getFirst().scoreRows())
                .extracting(row -> row.memberId())
                .contains("legacy-member")
                .doesNotContain("outsider");
    }

    @Test
    void canonicalGroupHistoryPreventsDeletedMemberFromResurrectingThroughLegacyOwner() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        ActivityEvent event = eventRecord("event-1", "canonical");
        String canonicalOwnerId = "event-1:sub-1:sub-1:group:1";
        String roomOwnerId = "random-room:event-1:sub-1:sub-1:group:1";
        EventLeaderboardEntry legacyMemberScore = scoreEntry("legacy-score", "legacy-member", 7);
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(event));
        when(eventLeaderboardEntriesRepository.findByEventIdAndSubEventId("event-1", "sub-1"))
                .thenReturn(List.of(legacyMemberScore));
        when(activitiesMembersService.queryMembers(
                anyString(), anyString(), any(Boolean.class), anyString(), anyString()))
                .thenReturn(List.of());
        when(activitiesMembersService.queryMembers(anyString(), anyString())).thenReturn(List.of());
        when(activitiesMembersService.hasStoredOwnerMembers(anyString(), anyString()))
                .thenAnswer(invocation -> "group".equals(invocation.getArgument(0))
                        && canonicalOwnerId.equals(invocation.getArgument(1)));

        var state = service.queryState("event-1", "sub-1");

        assertThat(state.groups().getFirst().advancingMemberIds())
                .doesNotContain("legacy-member");
        assertThat(state.groups().getFirst().scoreRows())
                .extracting(row -> row.memberId())
                .doesNotContain("legacy-member");
        verify(activitiesMembersService, never()).queryMembers("group", "sub-1:group:1");
    }

    @Test
    void removedScoreRowUsesTheStoredMemberNameInsteadOfTheEntryIdFallback() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        ActivityEvent event = eventRecord("event-1", "canonical");
        String groupId = "sub-1:group:1";
        String roomOwnerId = "random-room:event-1:sub-1:" + groupId;
        EventLeaderboardEntry removedScore = scoreEntry("removed-score", "nova-id", 7);
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(event));
        when(eventLeaderboardEntriesRepository.findByEventIdAndSubEventId("event-1", "sub-1"))
                .thenReturn(List.of(removedScore));
        when(activitiesMembersService.queryMembers(
                anyString(), anyString(), any(Boolean.class), anyString(), anyString()))
                .thenAnswer(invocation -> roomOwnerId.equals(invocation.getArgument(1))
                        ? List.of(activityMember("casey-id", "accepted"))
                        : List.of());
        when(activitiesMembersService.queryMembers(anyString(), anyString())).thenReturn(List.of());
        when(activitiesMembersService.queryStoredMemberStates("event", roomOwnerId))
                .thenReturn(Map.of(
                        "casey-id", new StoredMemberState("accepted", "Casey Bridge"),
                        "nova-id", new StoredMemberState("removed", "Nova Social")));
        when(activitiesMembersService.hasStoredOwnerMembers(anyString(), anyString()))
                .thenAnswer(invocation -> "event".equals(invocation.getArgument(0))
                        && roomOwnerId.equals(invocation.getArgument(1)));

        var state = service.queryState("event-1", "sub-1");

        assertThat(state.groups().getFirst().scoreRows())
                .filteredOn(row -> "nova-id".equals(row.memberId()))
                .singleElement()
                .satisfies(row -> {
                    assertThat(row.positionLabel()).isEqualTo("R");
                    assertThat(row.memberName()).isEqualTo("Nova Social");
                    assertThat(row.total()).isEqualTo(7);
                });
    }

    @Test
    void virtualSlotScoreAuthorizesAgainstParentAndPersistsAgainstSlot() {
        ActivitiesEventLeaderboardService service = new ActivitiesEventLeaderboardService(
                activityEventsRepository,
                activitySubEventGroupsRepository,
                activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository,
                activitiesMembersService,
                accessControlService);
        String slotId = "event-1:slot:slot-1:2026-06-15T13:30:00Z";
        ActivityEvent parent = eventRecord("event-1", "canonical");
        when(accessControlService.canCurrentActorSubmitLeaderboardEntry("member-1", "event-1")).thenReturn(true);
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(parent));
        when(eventLeaderboardEntriesRepository.findByEventIdAndSubEventId(slotId, "sub-1")).thenReturn(List.of());
        when(activitiesMembersService.queryMembers(
                anyString(), anyString(), any(Boolean.class), anyString(), anyString()))
                .thenReturn(List.of());

        service.upsertEntry(new EventLeaderboardEntryUpsertRequestDto(
                "member-1",
                slotId,
                "sub-1",
                "sub-1:group:1",
                "Score",
                "member-1",
                4,
                "note",
                null,
                null,
                null,
                null));

        verify(accessControlService).canCurrentActorSubmitLeaderboardEntry("member-1", "event-1");
        ArgumentCaptor<EventLeaderboardEntry> entryCaptor = ArgumentCaptor.forClass(EventLeaderboardEntry.class);
        verify(eventLeaderboardEntriesRepository).save(entryCaptor.capture());
        assertThat(entryCaptor.getValue().getEventId()).isEqualTo(slotId);
        assertThat(entryCaptor.getValue().getScoreValue()).isEqualTo(4);
    }

    @Test
    void tournamentGroupWritesRequireASlotOfTheManagedEvent() {
        var service = new ActivitiesEventLeaderboardService(
                activityEventsRepository, activitySubEventGroupsRepository, activitySubEventStageRuntimeRepository,
                eventLeaderboardEntriesRepository, activitiesMembersService, accessControlService);
        ActivityEvent parent = eventRecord("event-1", "host");
        parent.setCreatorUserId("host");
        ActivityEvent slot = eventRecord("foreign-slot", "other");
        slot.setParentEventId("event-2");
        when(activityEventsRepository.findBySourceId("event-1")).thenReturn(List.of(parent));
        when(activityEventsRepository.findBySourceId("foreign-slot")).thenReturn(List.of(slot));

        assertThatThrownBy(() -> service.saveTournamentGroup(new EventTournamentGroupUpsertRequestDto(
                "host", "event-1", "foreign-slot", "sub-1", "group-1", "A", 2, 4)))
                .isInstanceOf(org.springframework.web.server.ResponseStatusException.class)
                .hasMessageContaining("403");
        assertThatThrownBy(() -> service.deleteTournamentGroup(new EventTournamentGroupDeleteRequestDto(
                "host", "event-1", "foreign-slot", "sub-1", "group-1")))
                .isInstanceOf(org.springframework.web.server.ResponseStatusException.class)
                .hasMessageContaining("403");
        verify(activitySubEventStageRuntimeRepository, never()).save(any());
        verify(activitySubEventGroupsRepository, never()).save(any());
    }

    private ActivityEvent eventRecord(String sourceId, String suffix) {
        ActivityEvent record = new ActivityEvent();
        record.setId(sourceId + ":" + suffix);
        record.setSourceId(sourceId);
        record.setStatus(ActivityEvent.STATUS_ACTIVE);
        record.setSubEvents(List.of(subEvent("sub-1", 2, 3, 4)));
        return record;
    }

    private SubEventItem subEvent(String id, Integer groupCount, Integer groupCapacityMin, Integer groupCapacityMax) {
        return subEventForCapacity(
                id,
                groupCount == null || groupCapacityMax == null ? null : groupCount * groupCapacityMax,
                groupCapacityMin,
                groupCapacityMax);
    }

    private SubEventItem subEventForCapacity(
            String id,
            Integer capacityMax,
            Integer groupCapacityMin,
            Integer groupCapacityMax) {
        return new SubEventItem(
                id,
                "Tournament",
                null,
                null,
                null,
                null,
                null,
                groupCapacityMin,
                groupCapacityMax,
                "Score",
                1,
                false,
                null,
                null,
                capacityMax,
                null,
                null,
                null,
                null,
                null,
                null,
                null,
                null,
                null,
                null,
                null,
                null,
                null,
                null,
                null,
                null);
    }

    private ActivityMemberEntryDto activityMember(String userId, String status) {
        return new ActivityMemberEntryDto(
                "member-" + userId,
                userId,
                userId,
                "U",
                "male",
                "",
                status,
                "Member",
                status,
                null,
                null,
                null,
                false,
                null,
                null,
                "",
                null,
                null,
                List.of(),
                null,
                null,
                null,
                null,
                null);
    }

    private EventLeaderboardEntry scoreEntry(String id, String memberId, int value) {
        EventLeaderboardEntry entry = new EventLeaderboardEntry();
        entry.setId(id);
        entry.setEventId("event-1");
        entry.setSubEventId("sub-1");
        entry.setGroupId("sub-1:group:1");
        entry.setEntryType("score");
        entry.setMemberId(memberId);
        entry.setScoreValue(value);
        entry.setCreatedAtIso("2026-07-22T17:24:59Z");
        return entry;
    }
}
