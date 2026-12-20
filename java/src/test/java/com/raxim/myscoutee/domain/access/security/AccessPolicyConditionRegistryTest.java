package com.raxim.myscoutee.domain.access.security;

import static org.assertj.core.api.Assertions.assertThat;
import static org.assertj.core.api.Assertions.assertThatThrownBy;
import static org.mockito.Mockito.mock;
import static org.mockito.Mockito.when;

import java.util.List;

import org.junit.jupiter.api.Test;
import org.springframework.context.annotation.AnnotationConfigApplicationContext;

import com.raxim.myscoutee.common.config.mongo.MongoChangeStreamService;
import com.raxim.myscoutee.common.config.mongo.ScheduledMongoSessionRunner;
import com.raxim.myscoutee.domain.access.document.AccessPolicyDefinition;
import com.raxim.myscoutee.domain.access.repository.AccessGrantsRepository;
import com.raxim.myscoutee.domain.access.repository.AccessPolicyDefinitionsRepository;
import com.raxim.myscoutee.domain.access.security.condition.ActorCanManageMembersCondition;
import com.raxim.myscoutee.domain.access.security.condition.ActorCanTakeOverEventCondition;
import com.raxim.myscoutee.domain.access.security.condition.ActorMatchesSubjectCondition;
import com.raxim.myscoutee.domain.access.security.condition.PendingParticipationCondition;
import com.raxim.myscoutee.domain.platform.api.RuntimeConfiguration;

@org.junit.jupiter.api.Tag("standard")
class AccessPolicyConditionRegistryTest {
    @Test
    void springRegistersCommonAndBackendConditionsTogether() {
        var policy = new AccessPolicyDefinition();
        policy.setPolicyKey("members");
        policy.setPermission("members.read");
        policy.setResourceType("event");
        policy.setRequired(List.of("actorMatchesSubject", "actorCanManageMembers"));
        var definitions = mock(AccessPolicyDefinitionsRepository.class);
        when(definitions.findAll()).thenReturn(List.of(policy));
        var members = mock(MemberPolicyFacts.class);
        when(members.canManageMembers("event", "event-1", "owner")).thenReturn(true);

        try (var context = new AnnotationConfigApplicationContext()) {
            context.register(AccessControlService.class, ActorMatchesSubjectCondition.class,
                    ActorCanManageMembersCondition.class);
            context.registerBean(AccessPolicyDefinitionsRepository.class, () -> definitions);
            context.registerBean(MemberPolicyFacts.class, () -> members);
            context.registerBean(AccessGrantsRepository.class, () -> mock(AccessGrantsRepository.class));
            context.registerBean(RuntimeConfiguration.class, () -> mock(RuntimeConfiguration.class));
            context.registerBean(ChatPolicyFacts.class, () -> mock(ChatPolicyFacts.class));
            context.registerBean(MongoChangeStreamService.class, () -> mock(MongoChangeStreamService.class));
            context.registerBean(ScheduledMongoSessionRunner.class, () -> mock(ScheduledMongoSessionRunner.class));
            context.refresh();

            var access = context.getBean(AccessControlService.class);
            assertThat(access.can("members", "owner", "owner", "event-1")).isTrue();
            assertThat(access.can("members", "owner", "other", "event-1")).isFalse();
            assertThat(access.can("members", "other", "other", "event-1")).isFalse();
        }
    }

    @Test
    void resolvesConditionsByTrimmedCaseInsensitiveName() {
        AccessPolicyConditionRegistry registry = AccessPolicyTestSupport.conditionRegistry();

        assertThat(registry.named(" actorMatchesSubject ")).isInstanceOf(ActorMatchesSubjectCondition.class);
        assertThat(registry.named("ACTORCANMANAGEMEMBERS")).isInstanceOf(ActorCanManageMembersCondition.class);
        assertThat(registry.named("actorCanTakeOverEvent")).isInstanceOf(ActorCanTakeOverEventCondition.class);
        assertThat(registry.named("pendingParticipation")).isInstanceOf(PendingParticipationCondition.class);
    }

    @Test
    void rejectsDuplicateConditionNamesAtStartup() {
        AccessPolicyCondition first = new ActorMatchesSubjectCondition();
        AccessPolicyCondition second = new ActorMatchesSubjectCondition();

        assertThatThrownBy(() -> new AccessPolicyConditionRegistry(List.of(first, second)))
                .isInstanceOf(IllegalArgumentException.class)
                .hasMessageContaining("Duplicate access policy condition");
    }
}
