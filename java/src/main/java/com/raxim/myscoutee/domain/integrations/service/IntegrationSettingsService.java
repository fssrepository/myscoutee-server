package com.raxim.myscoutee.domain.integrations.service;

import com.raxim.myscoutee.domain.integrations.api.IntegrationAccountSummaries;
import java.util.Optional;
import org.springframework.http.HttpStatus;
import org.springframework.stereotype.Service;
import com.raxim.myscoutee.domain.integrations.dto.IntegrationAccess;
import com.raxim.myscoutee.domain.integrations.dto.IntegrationDtos.*;
import com.raxim.myscoutee.domain.integrations.dto.IntegrationClientDtos.*;
import com.raxim.myscoutee.domain.accounts.api.ProfileDirectory;

@Service
public class IntegrationSettingsService extends IntegrationSettings<IntegrationSettingsDto> {
    private final IntegrationTokenService tokens;
    private final McpAuthorizationService mcp;
    private final IntegrationAccountSummaries summaries;
    private final IntegrationPublicEndpointResolver endpoint;

    public IntegrationSettingsService(IntegrationTokenService tokens, McpAuthorizationService mcp,
            ProfileDirectory users, Optional<IntegrationAccountSummaries> summaries, IntegrationPublicEndpointResolver endpoint,
            com.raxim.myscoutee.domain.accounts.api.AccountIntegrationAccess accountIntegrationAccess) {
        super(tokens, users, accountIntegrationAccess);

        this.tokens = tokens; this.mcp = mcp;
        this.summaries = summaries.orElse(null); this.endpoint = endpoint;
    }


    @Override
    public IntegrationSettingsDto load(String owner, boolean admin) {
        var user = users.findByUserId(owner).orElseThrow(() -> error(HttpStatus.NOT_FOUND));
        var access = user.getIntegrationAccess() == null ? IntegrationAccess.initial() : user.getIntegrationAccess();
        var active = tokens.activeTokens(owner);
        var api = tokens.settings(owner, admin ? "/api/admin-client/v1" : endpoint.resolve(),
                admin ? IntegrationTokenService.ADMIN_SCOPE : IntegrationTokenService.INTEGRATION_SCOPE, active);
        return new IntegrationSettingsDto(api.baseUrl(), api.maxActiveTokens(), api.maxBatchSize(),
                api.tokens().stream().map(token -> token.withAccess(access.clientMode(token.id()))).toList(),
                admin || summaries == null ? api.affiliate() : summaries.summary(owner),
                admin || summaries == null ? api.participants() : summaries.participantSummary(owner),
                mcp.settings(active, access), access.revision());
    }
}
