package com.raxim.myscoutee.domain.integrations.config;

import static org.assertj.core.api.Assertions.assertThat;
import static org.mockito.Mockito.verify;
import static org.mockito.Mockito.verifyNoInteractions;
import static org.mockito.Mockito.when;

import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.Test;
import org.springframework.mock.web.MockFilterChain;
import org.springframework.mock.web.MockHttpServletRequest;
import org.springframework.mock.web.MockHttpServletResponse;
import org.springframework.security.core.context.SecurityContextHolder;

import com.raxim.myscoutee.domain.integrations.service.IntegrationTokenService;
import com.raxim.myscoutee.domain.integrations.service.IntegrationTokens.AuthenticatedIntegrationClient;

@org.junit.jupiter.api.Tag("standard")
class BackendIntegrationTokenAuthenticationFilterTest {
    private final IntegrationTokenService tokenService = org.mockito.Mockito.mock(IntegrationTokenService.class);
    private final com.raxim.myscoutee.domain.accounts.repository.UsersRepository users = org.mockito.Mockito.mock(com.raxim.myscoutee.domain.accounts.repository.UsersRepository.class);
    private final com.raxim.myscoutee.domain.accounts.service.CommunityGroupProfilesService profiles = org.mockito.Mockito.mock(com.raxim.myscoutee.domain.accounts.service.CommunityGroupProfilesService.class);
    private final IntegrationTokenAuthenticationFilter filter = new IntegrationTokenAuthenticationFilter(tokenService, new com.raxim.myscoutee.domain.accounts.service.ProfileDirectoryService(users, null),  profiles,
            new com.raxim.myscoutee.domain.integrations.service.IntegrationRoleAccessService(null, null), null, null);

    @org.junit.jupiter.api.BeforeEach void wireAuthenticationOwner() { org.springframework.test.util.ReflectionTestUtils.setField(filter, "profileAuthentication", new com.raxim.myscoutee.domain.accounts.service.ProfileAuthenticationService()); }

    @AfterEach
    void tearDown() {
        SecurityContextHolder.clearContext();
    }

    @Test void groupKeyKeepsItsGroupForEventsAndCannotCreateAccountAssets() throws Exception {
        var owner = new com.raxim.myscoutee.domain.accounts.document.Users();
        owner.setUserId("profile"); owner.setWorkspaceGroupId("group"); owner.setAccountUserId("account");
        when(tokenService.authenticateClient(org.mockito.ArgumentMatchers.any(), org.mockito.ArgumentMatchers.any(), org.mockito.ArgumentMatchers.any()))
            .thenReturn(new AuthenticatedIntegrationClient("profile", "key", "client"));
        when(users.findByUserId("profile")).thenReturn(java.util.Optional.of(owner));
        when(profiles.select("account", "group")).thenReturn(owner);
        var eventChain = new MockFilterChain();
        filter.doFilter(new MockHttpServletRequest("POST", "/integrations/v1/events"), new MockHttpServletResponse(), eventChain);
        assertThat(eventChain.getRequest()).isNotNull();
        assertThat(SecurityContextHolder.getContext().getAuthentication().getName()).isEqualTo("profile");
        assertThat(com.raxim.myscoutee.domain.accounts.service.CommunityGroupProfilesService.currentGroupId()).isEqualTo("group");
        for (String path : java.util.List.of("/integrations/v1/assets", "/api/integrations/v1/assets")) {
            for (String contentType : java.util.List.of("application/json", "multipart/form-data")) {
                var request = new MockHttpServletRequest("POST", path);
                request.setContentType(contentType);
                var response = new MockHttpServletResponse();
                var chain = new MockFilterChain();
                filter.doFilter(request, response, chain);
                assertThat(response.getStatus()).isEqualTo(403);
                assertThat(chain.getRequest()).isNull();
                assertThat(SecurityContextHolder.getContext().getAuthentication()).isNull();
            }
        }
        org.mockito.Mockito.verify(profiles, org.mockito.Mockito.never()).current(org.mockito.ArgumentMatchers.any());
    }

    @Test void baseKeyCreatesAssetsEvenWhenInteractiveSessionHasSelectedAGroup() throws Exception {
        var account = new com.raxim.myscoutee.domain.accounts.document.Users();
        account.setUserId("account"); account.setActiveWorkspaceGroupId("selected-group");
        when(tokenService.authenticateClient(org.mockito.ArgumentMatchers.any(), org.mockito.ArgumentMatchers.any(), org.mockito.ArgumentMatchers.any()))
            .thenReturn(new AuthenticatedIntegrationClient("account", "key", "client"));
        when(users.findByUserId("account")).thenReturn(java.util.Optional.of(account));
        var response = new MockHttpServletResponse();
        var chain = new MockFilterChain();
        filter.doFilter(new MockHttpServletRequest("POST", "/integrations/v1/assets"), response, chain);
        assertThat(response.getStatus()).isEqualTo(200);
        assertThat(chain.getRequest()).isNotNull();
        assertThat(SecurityContextHolder.getContext().getAuthentication().getName()).isEqualTo("account");
        assertThat(com.raxim.myscoutee.domain.accounts.service.CommunityGroupProfilesService.currentGroupId()).isNull();
        verifyNoInteractions(profiles);
    }

    @Test void groupKeyCannotOutliveAcceptedMembership() throws Exception {
        var owner = new com.raxim.myscoutee.domain.accounts.document.Users();
        owner.setUserId("profile"); owner.setWorkspaceGroupId("group"); owner.setAccountUserId("account");
        when(tokenService.authenticateClient(org.mockito.ArgumentMatchers.any(), org.mockito.ArgumentMatchers.any(), org.mockito.ArgumentMatchers.any()))
            .thenReturn(new AuthenticatedIntegrationClient("profile", "key", "client"));
        when(users.findByUserId("profile")).thenReturn(java.util.Optional.of(owner));
        when(profiles.select("account", "group")).thenThrow(new org.springframework.web.server.ResponseStatusException(org.springframework.http.HttpStatus.FORBIDDEN));
        var response = new MockHttpServletResponse(); var chain = new MockFilterChain();
        filter.doFilter(new MockHttpServletRequest("POST", "/integrations/v1/events"), response, chain);
        assertThat(response.getStatus()).isEqualTo(403);
        assertThat(chain.getRequest()).isNull();
    }
}
