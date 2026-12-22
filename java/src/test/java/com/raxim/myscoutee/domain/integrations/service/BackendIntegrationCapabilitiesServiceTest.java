package com.raxim.myscoutee.domain.integrations.service;

import com.raxim.myscoutee.domain.groups.service.CommunityGroupsService;

import static org.assertj.core.api.Assertions.assertThat;
import static org.assertj.core.api.Assertions.assertThatThrownBy;
import static org.mockito.Mockito.*;

import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.Test;
import org.springframework.security.authentication.UsernamePasswordAuthenticationToken;
import org.springframework.web.server.ResponseStatusException;
import com.raxim.myscoutee.domain.accounts.security.firebase.dto.FirebasePrincipal;
import com.raxim.myscoutee.domain.groups.document.CommunityGroup;
import com.raxim.myscoutee.domain.accounts.document.Users;
import com.raxim.myscoutee.domain.groups.repository.CommunityGroupsRepository;
import com.raxim.myscoutee.domain.access.security.AccessControlService;
import com.raxim.myscoutee.domain.integrations.service.IntegrationTokens.AuthenticatedIntegrationClient;

@org.junit.jupiter.api.Tag("standard")
class BackendIntegrationCapabilitiesServiceTest {
    @Test void readPackAddsReadsButCannotChangeProfileDomainOrBypassIdentity() {
        var profile = new Users(); profile.setUserId("base");
        when(groups.actor("base")).thenReturn(profile);
        when(groups.administeredGroups(profile)).thenReturn(List.of());
        var auth = authentication(profile);
        assertThatThrownBy(() -> service.requireRead(auth, null)).isInstanceOf(ResponseStatusException.class);
        auth.setDetails(new AuthenticatedIntegrationClient("base", "key", "client").withAccess(
                com.raxim.myscoutee.domain.integrations.dto.IntegrationAccess.Mode.READ));
        assertThat(service.describe(auth).operations()).contains("listEvents", "chatMessages", "listRatings")
                .doesNotContain("listCampaigns", "listCases", "saveAnnouncement");
        assertThatThrownBy(() -> service.requireRead(auth, "work")).isInstanceOf(ResponseStatusException.class);
        auth.setDetails(new AuthenticatedIntegrationClient("base", "key", "client").withAccess(
                com.raxim.myscoutee.domain.integrations.dto.IntegrationAccess.Mode.BLOCKED));
        assertThatThrownBy(() -> service.describe(auth)).isInstanceOf(ResponseStatusException.class);
    }
    private final CommunityGroupsService groups = mock(CommunityGroupsService.class);
    private final CommunityGroupsRepository repository = mock(CommunityGroupsRepository.class);
    private final AccessControlService access = mock(AccessControlService.class);
    private final IntegrationRoleAccessService roles = mock(IntegrationRoleAccessService.class);
    private final IntegrationCapabilitiesService service = new IntegrationCapabilitiesService(Optional.of(new GroupIntegrationCapabilities(groups, new com.raxim.myscoutee.domain.groups.service.GroupDirectoryService(repository, null), access)), roles);

    private UsernamePasswordAuthenticationToken authentication(Users profile) {
        var auth = new UsernamePasswordAuthenticationToken(new FirebasePrincipal(profile.getUserId(), null, "INTEGRATION", profile), null, List.of());
        auth.setDetails(new AuthenticatedIntegrationClient(profile.getUserId(), "key", "client"));
        return auth;
    }

    @Test void baseProfileUsesExistingCreatePoliciesAndDoesNotInventAdminRights() {
        var profile = new Users(); profile.setUserId("base"); profile.setName("Base");
        when(groups.actor("base")).thenReturn(profile);
        when(groups.administeredGroups(profile)).thenReturn(List.of());
        when(access.canCurrentActorCreateAsset("base", "*")).thenReturn(true);
        var result = service.describe(authentication(profile));
        assertThat(result.profileId()).isEqualTo("base");
        assertThat(result.groupId()).isNull();
        assertThat(result.operations()).contains("createAssets", "event").doesNotContain("createEvents", "inviteGroupParticipants", "createCampaigns");
        assertThat(result.inviteGroups()).isEmpty();
        verifyNoInteractions(repository);
    }

    @Test void groupProfileAdvertisesItsActualScopeAndNoAssetCreation() {
        var profile = new Users(); profile.setUserId("group-profile"); profile.setWorkspaceGroupId("g1");
        var account = new Users(); account.setUserId("account");
        var group = new CommunityGroup("g1", "account", "Team", null, null, null, "private", false, null, null, null, null, null, null);
        when(groups.actor("group-profile")).thenReturn(account);
        when(groups.administeredGroups(account)).thenReturn(List.of(group));
        when(repository.findById("g1")).thenReturn(Optional.of(group));
        when(access.canCurrentActorCreateEvent("group-profile", "*")).thenReturn(true);
        var result = service.describe(authentication(profile));
        assertThat(result.groupId()).isEqualTo("g1");
        assertThat(result.groupName()).isEqualTo("Team");
        assertThat(result.operations()).contains("createEvents", "inviteGroupParticipants").doesNotContain("createAssets");
        assertThat(result.inviteGroups()).extracting(item -> item.id()).containsExactly("g1");
        verify(access, never()).canCurrentActorCreateAsset(anyString(), anyString());
    }

    @Test void workConnectionAdvertisesCampaignCreationWithoutListing() {
        var profile = new Users(); profile.setUserId("work-profile"); profile.setWorkspaceGroupId("myscoutee-work");
        var group = new CommunityGroup("myscoutee-work", "account", "Work", null, null, null, "public", false,
                null, null, null, null, null, null, null, null, null, null, null, null, "work");
        when(groups.actor("work-profile")).thenReturn(profile);
        when(groups.administeredGroups(profile)).thenReturn(List.of());
        when(repository.findById("myscoutee-work")).thenReturn(Optional.of(group));
        assertThat(service.describe(authentication(profile)).operations()).contains("createCampaigns", "updateCampaign", "campaignAction").doesNotContain("listCampaigns", "campaignDetails");
    }

    @Test void rejectsNonIntegrationOrMismatchedIdentity() {
        assertThatThrownBy(() -> service.describe(null)).isInstanceOf(ResponseStatusException.class);
        var profile = new Users(); profile.setUserId("owner");
        var auth = authentication(profile);
        auth.setDetails(new AuthenticatedIntegrationClient("other", "key", "client"));
        assertThatThrownBy(() -> service.describe(auth)).isInstanceOf(ResponseStatusException.class);
        auth.setDetails(null);
        assertThatThrownBy(() -> service.describe(auth)).isInstanceOf(ResponseStatusException.class);
        assertThatThrownBy(() -> service.requireClient(auth)).isInstanceOf(ResponseStatusException.class);
        verifyNoInteractions(groups, repository, access);
    }
    @Test void roleDiscoveryAndExecutionRequireReadAndCurrentRoleWithoutWrites() {
        var profile = new Users(); profile.setUserId("operator");
        when(roles.privileged(profile)).thenReturn(true);
        when(roles.operator(profile)).thenReturn(true);
        var auth = authentication(profile);
        assertThat(service.describe(auth).operations()).isEmpty();
        assertThatThrownBy(() -> service.requireRoleRead(auth, "operator")).isInstanceOf(ResponseStatusException.class);
        auth.setDetails(new AuthenticatedIntegrationClient("operator", "key", "client").withAccess(
                com.raxim.myscoutee.domain.integrations.dto.IntegrationAccess.Mode.READ));
        assertThat(service.describe(auth).operations()).containsExactly("operatorMeasurements", "operatorRevenueReports");
        assertThat(service.requireRoleRead(auth, "operator")).isEqualTo("operator");
        assertThatThrownBy(() -> service.requireWrite(auth, null)).isInstanceOf(ResponseStatusException.class);
        assertThatThrownBy(() -> service.requireRoleRead(auth, "admin")).isInstanceOf(ResponseStatusException.class);
        when(roles.operator(profile)).thenReturn(false);
        assertThatThrownBy(() -> service.requireRoleRead(auth, "operator")).isInstanceOf(ResponseStatusException.class);
        verifyNoInteractions(groups, repository, access);
    }

    @Test void operatorReportPermissionIsScopedAndRestoredEvenWhenTheOwnerFails() {
        var profile = new Users(); profile.setUserId("operator");
        var auth = authentication(profile);
        auth.setDetails(new AuthenticatedIntegrationClient("operator", "key", "client").withAccess(
                com.raxim.myscoutee.domain.integrations.dto.IntegrationAccess.Mode.READ));
        when(roles.operator(profile)).thenReturn(true);
        var previous = org.springframework.security.core.context.SecurityContextHolder.createEmptyContext();
        previous.setAuthentication(auth);
        org.springframework.security.core.context.SecurityContextHolder.setContext(previous);
        try {
            assertThatThrownBy(() -> service.withOperatorReportRead(auth, () -> {
                var checked = org.springframework.security.core.context.SecurityContextHolder.getContext().getAuthentication();
                assertThat(checked.getPrincipal()).isSameAs(auth.getPrincipal());
                assertThat(checked.getDetails()).isSameAs(auth.getDetails());
                assertThat(checked.getAuthorities()).extracting(org.springframework.security.core.GrantedAuthority::getAuthority)
                        .contains(com.raxim.myscoutee.domain.operator.api.MeasurementReports.INTEGRATION_READ_AUTHORITY);
                throw new IllegalStateException("owner failed");
            })).isInstanceOf(IllegalStateException.class).hasMessage("owner failed");
            assertThat(org.springframework.security.core.context.SecurityContextHolder.getContext()).isSameAs(previous);
            when(roles.operator(profile)).thenReturn(false);
            assertThatThrownBy(() -> service.withOperatorReportRead(auth, () -> { throw new AssertionError("unauthorized read"); }))
                    .isInstanceOf(ResponseStatusException.class);
            when(roles.operator(profile)).thenReturn(true);
            auth.setDetails(new AuthenticatedIntegrationClient("operator", "key", "client"));
            assertThatThrownBy(() -> service.withOperatorReportRead(auth, () -> { throw new AssertionError("write-only integration"); }))
                    .isInstanceOf(ResponseStatusException.class);
        } finally { org.springframework.security.core.context.SecurityContextHolder.clearContext(); }
    }

    @Test void personalApiStartsWithoutProductOwnersAndKeepsIdentityAndAccessChecks() {
        var profile = new Users(); profile.setUserId("personal"); profile.setName("Personal");
        var auth = authentication(profile);
        try (var context = new org.springframework.context.annotation.AnnotationConfigApplicationContext()) {
            context.registerBean(IntegrationRoleAccessService.class, () -> roles);
            context.register(IntegrationCapabilitiesService.class);
            context.refresh();
            var personal = context.getBean(IntegrationCapabilitiesService.class);
            assertThat(personal.describe(auth).operations()).isEmpty();
            assertThat(personal.requireWrite(auth, null)).isEqualTo("personal");
            auth.setDetails(new AuthenticatedIntegrationClient("personal", "key", "client").withAccess(
                    com.raxim.myscoutee.domain.integrations.dto.IntegrationAccess.Mode.READ));
            var read = personal.describe(auth);
            assertThat(read.operations()).containsExactly("listChats", "chatDetails", "chatMessages", "listNotifications");
            assertThat(read.inviteGroups()).isEmpty();
            assertThat(read.groupId()).isNull();
            assertThat(personal.requireRead(auth, null)).isEqualTo("personal");
            assertThatThrownBy(() -> personal.requireRead(auth, "community")).isInstanceOf(ResponseStatusException.class);
            auth.setDetails(new AuthenticatedIntegrationClient("foreign", "key", "client"));
            assertThatThrownBy(() -> personal.describe(auth)).isInstanceOf(ResponseStatusException.class);
            auth.setDetails(new AuthenticatedIntegrationClient("personal", "key", "client").withAccess(
                    com.raxim.myscoutee.domain.integrations.dto.IntegrationAccess.Mode.BLOCKED));
            assertThatThrownBy(() -> personal.describe(auth)).isInstanceOf(ResponseStatusException.class);
        }
        verifyNoInteractions(groups, repository, access);
    }

    @Test void productDiscoveryKeepsTheExactOperationOrderAndOneReadPerOwner() {
        var profile = new Users(); profile.setUserId("base");
        when(groups.actor("base")).thenReturn(profile);
        when(groups.administeredGroups(profile)).thenReturn(List.of());
        when(access.canCurrentActorCreateEvent("base", "*")).thenReturn(true);
        when(access.canCurrentActorCreateAsset("base", "*")).thenReturn(true);
        var auth = authentication(profile);
        auth.setDetails(new AuthenticatedIntegrationClient("base", "key", "client").withAccess(
                com.raxim.myscoutee.domain.integrations.dto.IntegrationAccess.Mode.FULL));
        assertThat(service.describe(auth).operations()).containsExactly("event", "encounters", "inviteParticipants",
                "createEvents", "createAssets", "listEvents", "eventDetails", "listGroups", "groupDetails",
                "listChats", "chatDetails", "chatMessages", "listNotifications", "listRatings", "listAssets", "assetDetails");
        var order = inOrder(groups, access);
        order.verify(groups).actor("base");
        order.verify(groups).administeredGroups(profile);
        order.verify(access).canCurrentActorCreateEvent("base", "*");
        order.verify(access).canCurrentActorCreateAsset("base", "*");
        verifyNoMoreInteractions(groups, access);
        verifyNoInteractions(repository);
    }

    @Test void installedProductOwnerFailureIsNotReplacedByPersonalOperations() {
        var profile = new Users(); profile.setUserId("base");
        when(groups.actor("base")).thenThrow(new IllegalStateException("groups unavailable"));
        assertThatThrownBy(() -> service.describe(authentication(profile))).hasMessage("groups unavailable");
        verifyNoInteractions(repository, access);
    }

}
