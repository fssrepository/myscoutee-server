package com.raxim.myscoutee.domain.platform.dto;

import java.util.List;
import com.fasterxml.jackson.annotation.JsonInclude;
import com.fasterxml.jackson.annotation.JsonProperty;
import jakarta.validation.Valid;
import jakarta.validation.constraints.Email;
import jakarta.validation.constraints.NotBlank;
import jakarta.validation.constraints.NotNull;
import jakarta.validation.constraints.Size;
import com.raxim.myscoutee.domain.platform.dto.DeploymentDtos.DeploymentBrandingDto;
import com.raxim.myscoutee.domain.platform.dto.DeploymentDtos.DeploymentPrivacyContactDto;
import com.raxim.myscoutee.domain.platform.dto.DeploymentDtos.DeploymentSocialLinkDto;
import com.raxim.myscoutee.domain.platform.dto.DeploymentDtos.IntegrationConfigurationDto;
import com.raxim.myscoutee.domain.platform.dto.DeploymentDtos.FirebaseConfigurationDto;
import com.raxim.myscoutee.domain.platform.dto.DeploymentDtos.BrandingUpdateDto;
import com.raxim.myscoutee.domain.platform.dto.DeploymentDtos.IntegrationUpdateDto;
import com.raxim.myscoutee.domain.platform.dto.DeploymentDtos.PrivacyContactUpdateDto;
import com.raxim.myscoutee.domain.platform.dto.DeploymentDtos.FirebaseUpdateDto;

public final class OperatorConfigurationDtos {
    private OperatorConfigurationDtos() {
    }

    @JsonInclude(JsonInclude.Include.ALWAYS)
    public record DeploymentPublicConfigurationDto(
            String productName,
            Integer logoCharacterIndex,
            String homeLabel,
            String logoUrl,
            long revision,
            String paymentProviderId,
            boolean firebaseMessagingConfigured,
            List<DeploymentSocialLinkDto> socialLinks,
            DeploymentPrivacyContactDto privacyContact) {
    }

    @JsonInclude(JsonInclude.Include.ALWAYS)
    public record PaymentProviderDto(
            String id,
            String label,
            String logoUrl,
            String logoAlt,
            String palette) {
    }

    @JsonInclude(JsonInclude.Include.ALWAYS)
    public record PaymentConfigurationDto(
            List<PaymentProviderDto> availableProviders,
            String providerId,
            String publicBaseUrl,
            String merchantAccount,
            boolean credentialConfigured,
            String credentialMask,
            String exchangeRateUrl) {
        public PaymentConfigurationDto(List<PaymentProviderDto> providers, String provider, String url, String merchant, boolean configured, String mask) {
            this(providers, provider, url, merchant, configured, mask, null);
        }
    }

    @JsonInclude(JsonInclude.Include.ALWAYS)
    public record OperatorConfigurationDto(
            String capability,
            String unavailableReason,
            List<String> adminEmails,
            DeploymentPrivacyContactDto privacyContact,
            List<DeploymentSocialLinkDto> socialLinks,
            DeploymentBrandingDto branding,
            IntegrationConfigurationDto integration,
            PaymentConfigurationDto payment,
            FirebaseConfigurationDto firebase,
            String updatedAt) {
        public OperatorConfigurationDto(
                String capability,
                String unavailableReason,
                List<String> adminEmails,
                DeploymentPrivacyContactDto privacyContact,
                List<DeploymentSocialLinkDto> socialLinks,
                DeploymentBrandingDto branding,
                PaymentConfigurationDto payment,
                FirebaseConfigurationDto firebase,
                String updatedAt) {
            this(
                    capability,
                    unavailableReason,
                    adminEmails,
                    privacyContact,
                    socialLinks,
                    branding,
                    null,
                    payment,
                    firebase,
                    updatedAt);
        }

        public OperatorConfigurationDto(
                String capability,
                String unavailableReason,
                List<String> adminEmails,
                List<DeploymentSocialLinkDto> socialLinks,
                DeploymentBrandingDto branding,
                PaymentConfigurationDto payment,
                FirebaseConfigurationDto firebase,
                String updatedAt) {
            this(
                    capability,
                    unavailableReason,
                    adminEmails,
                    null,
                    socialLinks,
                    branding,
                    null,
                    payment,
                    firebase,
                    updatedAt);
        }
    }

    public record PaymentUpdateDto(
            @Size(max = 64) String providerId,
            @Size(max = 2048) String publicBaseUrl,
            @Size(max = 254) String merchantAccount,
            @JsonProperty(access = JsonProperty.Access.WRITE_ONLY)
            @Size(max = 16384) String credential,
            @Size(max = 2048) String exchangeRateUrl) {
        public PaymentUpdateDto(String provider, String url, String merchant, String credential) {
            this(provider, url, merchant, credential, null);
        }
        public PaymentUpdateDto(
                String providerId,
                String credential) {
            this(providerId, null, null, credential);
        }
    }

    public record OperatorConfigurationUpdateDto(
            @NotNull @Size(max = 32)
            List<@NotBlank @Email @Size(max = 254) String> adminEmails,
            @Valid PrivacyContactUpdateDto privacyContact,
            @NotNull @Size(max = 12)
            List<@NotNull @Valid DeploymentSocialLinkDto> socialLinks,
            @NotNull @Valid BrandingUpdateDto branding,
            @Valid IntegrationUpdateDto integration,
            @Valid PaymentUpdateDto payment,
            @Valid FirebaseUpdateDto firebase) {
        public OperatorConfigurationUpdateDto(
                List<String> adminEmails,
                PrivacyContactUpdateDto privacyContact,
                List<DeploymentSocialLinkDto> socialLinks,
                BrandingUpdateDto branding,
                PaymentUpdateDto payment,
                FirebaseUpdateDto firebase) {
            this(
                    adminEmails,
                    privacyContact,
                    socialLinks,
                    branding,
                    null,
                    payment,
                    firebase);
        }

        public OperatorConfigurationUpdateDto(
                List<String> adminEmails,
                List<DeploymentSocialLinkDto> socialLinks,
                BrandingUpdateDto branding,
                PaymentUpdateDto payment,
                FirebaseUpdateDto firebase) {
            this(
                    adminEmails,
                    null,
                    socialLinks,
                    branding,
                    null,
                    payment,
                    firebase);
        }
    }

}
