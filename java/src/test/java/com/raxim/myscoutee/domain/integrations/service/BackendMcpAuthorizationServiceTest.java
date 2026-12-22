package com.raxim.myscoutee.domain.integrations.service;

import com.raxim.myscoutee.domain.accounts.document.Users;
import com.raxim.myscoutee.domain.accounts.repository.UsersRepository;
import com.raxim.myscoutee.domain.groups.repository.CommunityGroupsRepository;
import com.raxim.myscoutee.domain.accounts.service.CommunityGroupProfilesService;
import com.raxim.myscoutee.domain.integrations.dto.IntegrationAccess;
import com.raxim.myscoutee.domain.integrations.document.IntegrationToken;
import com.raxim.myscoutee.domain.integrations.repository.IntegrationTokensRepository;
import com.raxim.myscoutee.domain.integrations.repository.IntegrationWebhookSubscriptionsRepository;
import com.raxim.myscoutee.domain.integrations.repository.McpAuthorizationRepository;
import com.raxim.myscoutee.domain.integrations.repository.McpOAuthClientsRepository;

import static org.assertj.core.api.Assertions.*;
import static org.mockito.Mockito.*;
import static com.raxim.myscoutee.domain.integrations.service.IntegrationTokenService.hash;
import java.time.Instant;
import java.util.*;
import org.junit.jupiter.api.*;
import org.springframework.data.mongodb.core.MongoTemplate;
import com.raxim.myscoutee.common.config.mongo.*;

import com.raxim.myscoutee.domain.integrations.dto.McpDtos;

@org.junit.jupiter.api.Tag("standard")
class BackendMcpAuthorizationServiceTest {
    final IntegrationTokensRepository tokens = mock(IntegrationTokensRepository.class);
    final McpAuthorizationRepository grants = mock(McpAuthorizationRepository.class);
    final UsersRepository users = mock(UsersRepository.class);
    final CommunityGroupsRepository groups = mock(CommunityGroupsRepository.class);
    final IntegrationPublicEndpointResolver endpoint = mock(IntegrationPublicEndpointResolver.class);
    final IntegrationTokenService keys = spy(new IntegrationTokenService(tokens,
            mock(IntegrationWebhookSubscriptionsRepository.class), mock(MongoTemplate.class)));
    final McpOAuthClientsRepository registrations = mock(McpOAuthClientsRepository.class);
    final CommunityGroupProfilesService profiles = mock(CommunityGroupProfilesService.class);
    final com.raxim.myscoutee.domain.platform.config.ConfigProperties config = new com.raxim.myscoutee.domain.platform.config.ConfigProperties();
    final ScheduledMongoSessionRunner databases = mock(ScheduledMongoSessionRunner.class);
    final McpAuthorizationService service = new McpAuthorizationService(keys,  tokens,  grants, new com.raxim.myscoutee.domain.accounts.service.ProfileDirectoryService(users, null),  Optional.of(new GroupMcpWorkspaceAccess(profiles, new com.raxim.myscoutee.domain.groups.service.GroupDirectoryService(groups, null))), endpoint, registrations, config, databases);
    final String id = UUID.randomUUID().toString(), verifier = "x".repeat(43);
    IntegrationToken client;
    @BeforeEach void setup() {
        when(endpoint.resolve()).thenReturn("https://app.example/api/integrations/v1");
        client = new IntegrationToken(); client.setId(id); client.setScope("mcp"); client.setOwnerUserId("owner");
        client.setName("Claude"); client.setRedirectUri("https://client.example/callback");
        client.setExpiresAtIso(Instant.now().plusSeconds(86400).toString());
        when(tokens.findById(id)).thenReturn(Optional.of(client));
        Users owner = new Users(); owner.setUserId("owner"); owner.setName("Owner");
        owner.setIntegrationAccess(new com.raxim.myscoutee.domain.integrations.dto.IntegrationAccess(1, com.raxim.myscoutee.domain.integrations.dto.IntegrationAccess.Mode.WRITE, Map.of()));
        when(users.findByUserId("owner")).thenReturn(Optional.of(owner));
    }
    @AfterEach void cleanup() { MongoSessionModeContext.clear(); }
    McpDtos.Authorization request(String callback, String resource, String challenge) {
        return new McpDtos.Authorization(id, callback, resource, "myscoutee:api", "code", challenge, "S256", "state +/?&");
    }
    McpDtos.Authorization request() { return request(client.getRedirectUri(), service.resource(), hash(verifier)); }

    @Test void personalConsentStartsWithoutWorkspaceServicesAndKeepsExistingAccountReads() {
        try (var context = new org.springframework.context.annotation.AnnotationConfigApplicationContext()) {
            context.registerBean(IntegrationTokenService.class, () -> keys);
            context.registerBean(IntegrationTokensRepository.class, () -> tokens);
            context.registerBean(McpAuthorizationRepository.class, () -> grants);
            context.registerBean(com.raxim.myscoutee.domain.accounts.api.ProfileDirectory.class,
                    () -> new com.raxim.myscoutee.domain.accounts.service.ProfileDirectoryService(users, null));
            context.registerBean(MongoTemplate.class, () -> mock(MongoTemplate.class));
            context.registerBean(IntegrationPublicEndpointResolver.class, () -> endpoint);
            context.registerBean(McpOAuthClientsRepository.class, () -> registrations);
            context.registerBean(com.raxim.myscoutee.domain.platform.api.RuntimeConfiguration.class, () -> config);
            context.registerBean(ScheduledMongoSessionRunner.class, () -> databases);
            context.register(McpAuthorizationService.class);
            context.refresh();
            var personal = context.getBean(McpAuthorizationService.class);
            assertThat(personal.context("owner", request()).groupName()).isNull();
            verify(users, times(4)).findByUserId("owner");
            clearInvocations(users);
            assertThat(personal.authorize("owner", new McpDtos.Consent(request(), true)).url()).contains("?code=mcc_");
            verify(users, times(4)).findByUserId("owner");
            verifyNoInteractions(profiles, groups);
            verify(grants).save(any());

            var owner = users.findByUserId("owner").orElseThrow();
            owner.setWorkspaceGroupId("workspace");
            clearInvocations(grants);
            assertThatThrownBy(() -> personal.authorize("owner", new McpDtos.Consent(request(), true)))
                    .hasMessageContaining("access_denied");
            verifyNoInteractions(grants);
        }
    }

    @Test void workspaceConsentPreservesSelectionThenNameLookupIncludingAnUnnamedGroup() {
        var owner = users.findByUserId("owner").orElseThrow();
        owner.setAccountUserId("account"); owner.setWorkspaceGroupId("workspace");
        var group = mock(com.raxim.myscoutee.domain.groups.document.CommunityGroup.class);
        when(groups.findById("workspace")).thenReturn(Optional.of(group));
        when(profiles.select("account", "workspace")).thenReturn(owner);
        clearInvocations(users);
        assertThat(service.context("owner", request()).groupName()).isNull();
        var order = inOrder(profiles, groups);
        order.verify(profiles).select("account", "workspace");
        order.verify(groups).findById("workspace");
        verify(users, times(4)).findByUserId("owner");
        verifyNoMoreInteractions(profiles, groups, users);
        when(group.name()).thenReturn("Workspace");
        assertThat(service.context("owner", request()).groupName()).isEqualTo("Workspace");
    }

    @Test void workspaceSelectionMismatchAndOwnerFailureCannotIssueAuthorization() {
        var owner = users.findByUserId("owner").orElseThrow();
        owner.setAccountUserId("account"); owner.setWorkspaceGroupId("workspace");
        var other = new Users(); other.setUserId("other");
        when(profiles.select("account", "workspace")).thenReturn(other);
        assertThatThrownBy(() -> service.authorize("owner", new McpDtos.Consent(request(), true)))
                .hasMessageContaining("access_denied");
        when(profiles.select("account", "workspace")).thenThrow(new IllegalStateException("workspace unavailable"));
        assertThatThrownBy(() -> service.authorize("owner", new McpDtos.Consent(request(), true)))
                .hasMessage("workspace unavailable");
        verifyNoInteractions(grants, groups);
    }

    @Test void absentWorkspaceAndFailedNameLookupKeepTheirExistingErrors() {
        var owner = users.findByUserId("owner").orElseThrow();
        owner.setAccountUserId("account"); owner.setWorkspaceGroupId("workspace");
        when(profiles.select("account", "workspace")).thenReturn(owner);
        assertThatThrownBy(() -> service.context("owner", request())).hasMessageContaining("access_denied");
        when(groups.findById("workspace")).thenThrow(new IllegalStateException("directory unavailable"));
        assertThatThrownBy(() -> service.context("owner", request())).hasMessage("directory unavailable");
        verifyNoInteractions(grants);
    }
}
