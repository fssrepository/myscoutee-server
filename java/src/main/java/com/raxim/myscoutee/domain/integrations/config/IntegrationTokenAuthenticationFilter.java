package com.raxim.myscoutee.domain.integrations.config;

import java.io.IOException;
import org.springframework.stereotype.Component;
import org.springframework.util.StringUtils;
import com.raxim.myscoutee.domain.integrations.service.IntegrationTokenService;
import com.raxim.myscoutee.domain.integrations.service.IntegrationRoleAccessService;
import com.raxim.myscoutee.domain.accounts.api.AccountWorkspaces;
import com.raxim.myscoutee.domain.accounts.api.ProfileDirectory;
import org.springframework.web.server.ResponseStatusException;
import com.raxim.myscoutee.domain.integrations.service.IntegrationTokens.AuthenticatedIntegrationClient;
import jakarta.servlet.http.HttpServletRequest;
import jakarta.servlet.http.HttpServletResponse;
import com.raxim.myscoutee.domain.accounts.api.WorkspaceProfile;

@Component
public class IntegrationTokenAuthenticationFilter extends IntegrationAuthenticationFilter {
    private final AccountWorkspaces profiles;

    public IntegrationTokenAuthenticationFilter(IntegrationTokenService tokenService,
            ProfileDirectory users, AccountWorkspaces profiles, IntegrationRoleAccessService roles,
            com.raxim.myscoutee.domain.accounts.api.ProfileAuthentication profileAuthentication,
            org.springframework.beans.factory.ObjectProvider<com.raxim.myscoutee.domain.integrations.service.McpAuthorizationService> mcp) {
        super(tokenService, users, roles, profileAuthentication, mcp);
        this.profiles = profiles;
    }

    @Override
    WorkspaceProfile requireWorkspaceOwner(WorkspaceProfile owner, AuthenticatedIntegrationClient client,
            HttpServletRequest request, HttpServletResponse response) throws IOException {
        var selected = profiles.select(owner.getAccountUserId(), owner.getWorkspaceGroupId());
        owner = users.findByUserId(selected.getUserId())
                .orElseThrow(() -> new ResponseStatusException(org.springframework.http.HttpStatus.UNAUTHORIZED));
        if (!client.ownerUserId().equals(owner.getUserId())) {
            response.sendError(HttpServletResponse.SC_FORBIDDEN);
            return null;
        }
        if (request.getRequestURI().matches("/(?:api/)?integrations/v1/assets(?:/.*)?")
                && StringUtils.hasText(owner.getWorkspaceGroupId())) {
            response.sendError(HttpServletResponse.SC_FORBIDDEN,
                    "Asset creation requires an integration key issued by the base profile.");
            return null;
        }
        return owner;
    }
}
