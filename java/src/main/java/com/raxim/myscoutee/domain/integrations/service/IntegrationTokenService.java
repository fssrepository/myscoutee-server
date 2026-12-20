package com.raxim.myscoutee.domain.integrations.service;

import java.time.Instant;
import java.util.List;
import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.stereotype.Service;
import com.raxim.myscoutee.domain.integrations.document.IntegrationToken;
import com.raxim.myscoutee.domain.integrations.dto.IntegrationDtos.IntegrationSettingsDto;
import com.raxim.myscoutee.domain.integrations.dto.IntegrationClientDtos.IntegrationTokenDto;
import com.raxim.myscoutee.domain.integrations.repository.IntegrationTokensRepository;
import com.raxim.myscoutee.domain.integrations.repository.IntegrationWebhookSubscriptionsRepository;

@Service
public class IntegrationTokenService extends IntegrationTokens {
    private final IntegrationWebhookSubscriptionsRepository webhookSubscriptionsRepository;

    public IntegrationTokenService(
            IntegrationTokensRepository tokensRepository,
            IntegrationWebhookSubscriptionsRepository webhookSubscriptionsRepository,
            MongoTemplate mongoTemplate) {
        super(tokensRepository, mongoTemplate);
        this.webhookSubscriptionsRepository = webhookSubscriptionsRepository;
    }

    public IntegrationSettingsDto settings(String ownerUserId, String baseUrl) {
        return settings(ownerUserId, baseUrl, INTEGRATION_SCOPE);
    }

    public IntegrationSettingsDto settings(String ownerUserId, String baseUrl, String scope) {
        return settings(ownerUserId, baseUrl, scope, activeTokens(ownerUserId));
    }

    IntegrationSettingsDto settings(String ownerUserId, String baseUrl, String scope, List<IntegrationToken> active) {
        requireOwner(ownerUserId);
        List<IntegrationTokenDto> activeTokens = active.stream()
                .filter(token -> matchesScope(token, scope))
                .map(this::toDto)
                .toList();
        return new IntegrationSettingsDto(
                baseUrl,
                MAX_ACTIVE_TOKENS,
                MAX_BATCH_SIZE,
                activeTokens);
    }

    @Override public void revoke(String ownerUserId, String tokenId, String scope) {
        IntegrationToken token = revokeToken(ownerUserId, tokenId, scope);
        webhookSubscriptionsRepository.findByTokenId(token.getId()).forEach(subscription -> {
            subscription.setEnabled(false);
            subscription.setUpdatedAtIso(Instant.now().toString());
            webhookSubscriptionsRepository.save(subscription);
        });
    }
}
