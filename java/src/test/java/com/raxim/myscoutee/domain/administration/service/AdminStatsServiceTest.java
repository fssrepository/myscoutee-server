package com.raxim.myscoutee.domain.administration.service;

import com.raxim.myscoutee.domain.affinity.service.AdminGraphScienceService;

import static org.assertj.core.api.Assertions.assertThat;
import static org.mockito.Mockito.mock;
import static org.mockito.Mockito.when;

import java.util.Map;

import org.junit.jupiter.api.Test;

import com.raxim.myscoutee.domain.administration.document.AdminStatsSnapshot;
import com.raxim.myscoutee.domain.administration.dto.AdminDtos.AdminStatsBreakdownItemDto;
import com.raxim.myscoutee.domain.administration.dto.AdminDtos.AdminStatsDashboardDto;
import com.raxim.myscoutee.domain.administration.repository.AdminStatsRepository;
import com.raxim.myscoutee.domain.accounts.repository.UsersRepository;

@org.junit.jupiter.api.Tag("standard")
class AdminStatsServiceTest {
    @Test
    void eventParticipationIncludesEveryDisplayedEventInteraction() {
        AdminStatsSnapshot snapshot = AdminStatsSnapshot.createDefault("global");
        snapshot.setCounters(Map.of(
                "event.members.changed", 5L,
                "event.member.joined", 2L,
                "event.member.invited", 3L,
                "feedback.submitted", 4L,
                "asset.requests.changed", 7L));
        AdminStatsRepository repository = mock(AdminStatsRepository.class);
        when(repository.globalSnapshotOrDefault()).thenReturn(snapshot);
        var messages = new org.springframework.context.support.StaticMessageSource();
        var locale = org.springframework.context.i18n.LocaleContextHolder.getLocale();
        messages.addMessage("stats.kpi.profile.visibility.caption", locale, "P {public} F {friends} H {host}");
        messages.addMessage("stats.graph.value.unavailable", locale, "missing");
        snapshot.setProfileVisibilityCounts(Map.of("public", 3L, "friends only", 2L));
        AdminStatsService service = new AdminStatsService(
                repository,
                new com.raxim.myscoutee.domain.accounts.service.ProfileStatisticsService(mock(UsersRepository.class)),
                mock(com.raxim.myscoutee.domain.administration.api.AdministrativeActors.class),
                mock(com.raxim.myscoutee.domain.administration.service.AdminTelemetryScopeService.class),
                mock(AdminGraphScienceService.class), messages);

        AdminStatsDashboardDto dashboard = service.dashboard("admin-user");
        assertThat(dashboard.kpis().getFirst().caption()).isEqualTo("P 3 F 2 H 0");
        assertThat(dashboard.graph().metrics().getLast().valueLabel()).isEqualTo("missing");
        AdminStatsBreakdownItemDto eventParticipation = dashboard.segments().stream()
                .filter(segment -> "activities".equals(segment.key()))
                .flatMap(segment -> segment.items().stream())
                .filter(item -> "event.members.changed".equals(item.key()))
                .findFirst()
                .orElseThrow();

        assertThat(eventParticipation.value()).isEqualTo(14L);
        assertThat(eventParticipation.total()).isEqualTo(21L);
    }
}
