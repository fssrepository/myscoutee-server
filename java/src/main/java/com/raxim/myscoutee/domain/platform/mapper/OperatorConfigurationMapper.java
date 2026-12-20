package com.raxim.myscoutee.domain.platform.mapper;

import java.util.List;
import org.springframework.stereotype.Component;
import org.springframework.util.StringUtils;
import com.raxim.myscoutee.domain.platform.document.DeploymentConfiguration;
import com.raxim.myscoutee.domain.platform.dto.OperatorConfigurationDtos.DeploymentPublicConfigurationDto;
import com.raxim.myscoutee.domain.platform.dto.DeploymentDtos.IntegrationConfigurationDto;
import com.raxim.myscoutee.domain.platform.dto.OperatorConfigurationDtos.OperatorConfigurationDto;
import com.raxim.myscoutee.domain.platform.dto.OperatorConfigurationDtos.PaymentConfigurationDto;
import com.raxim.myscoutee.domain.platform.dto.OperatorConfigurationDtos.PaymentProviderDto;

@Component
public class OperatorConfigurationMapper extends DeploymentMapper {
    public DeploymentPublicConfigurationDto toPublicConfiguration(
            DeploymentConfiguration configuration) {
        DeploymentConfiguration.Branding branding = configuration.getBranding();
        return new DeploymentPublicConfigurationDto(
                requireText(branding.getProductName(), "Deployment product name"),
                logoCharacterIndex(branding),
                requireText(branding.getHomeLabel(), "Deployment home label"),
                safeText(branding.getLogoUrl()),
                branding.getRevision(),
                blankToNull(configuration.getPayment().getProviderId()),
                configuration.getFirebase().getMessagingCredentialEnvelope() != null,
                toSocialLinks(configuration),
                toPrivacyContact(configuration));
    }

    public OperatorConfigurationDto toOperatorConfiguration(
            DeploymentConfiguration configuration,
            List<PaymentProviderDto> availableProviders,
            List<String> adminEmails,
            String unavailableReason) {
        DeploymentConfiguration.Payment payment = configuration.getPayment();
        DeploymentConfiguration.Integration integration =
                configuration.getIntegration();
        boolean credentialConfigured = payment.getCredentialEnvelope() != null;
        return new OperatorConfigurationDto(
                StringUtils.hasText(unavailableReason)
                        ? "BACKEND_UNAVAILABLE"
                        : "AVAILABLE",
                StringUtils.hasText(unavailableReason) ? unavailableReason.trim() : null,
                adminEmails == null ? List.of() : List.copyOf(adminEmails),
                toPrivacyContact(configuration),
                toSocialLinks(configuration),
                toBranding(configuration),
                new IntegrationConfigurationDto(
                        blankToNull(integration.getPublicBaseUrl())),
                new PaymentConfigurationDto(
                        availableProviders == null ? List.of() : List.copyOf(availableProviders),
                        blankToNull(payment.getProviderId()),
                        blankToNull(payment.getPublicBaseUrl()),
                        blankToNull(payment.getMerchantAccount()),
                        credentialConfigured,
                        credentialConfigured
                                ? payment.getCredentialMask().trim()
                                : null,
                        payment.getExchangeRateUrl()),
                toFirebaseConfiguration(configuration),
                blankToNull(configuration.getUpdatedAt()));
    }


}
