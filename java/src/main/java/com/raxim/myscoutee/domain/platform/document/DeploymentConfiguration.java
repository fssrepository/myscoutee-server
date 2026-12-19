package com.raxim.myscoutee.domain.platform.document;

import com.raxim.myscoutee.domain.platform.dto.EncryptedSecret;

import java.util.List;

import org.springframework.data.annotation.Id;
import org.springframework.data.annotation.Version;
import org.springframework.data.mongodb.core.mapping.Document;

@Document(collection = "deploymentConfigurations")
@lombok.Getter @lombok.Setter
public class DeploymentConfiguration implements com.raxim.myscoutee.domain.platform.api.DeploymentSettings.Configuration, DeploymentView {
    public static final String SINGLETON_ID = DeploymentView.SINGLETON_ID;
    public static final String SCHEMA_VERSION = "1.6.0";

    @Id
    private String id;
    @Version
    private Long version;
    private String schemaVersion;
    private Branding branding;
    private List<SocialLink> socialLinks;
    private PrivacyContact privacyContact;
    private Integration integration;
    private Payment payment;
    private Firebase firebase;
    private String updatedAt;

    @lombok.Getter @lombok.Setter
    public static class Branding implements DeploymentView.BrandingView {
        private String productName;
        private Integer logoCharacterIndex;
        private String homeLabel;
        private String logoUrl;
        private Long revision;

    }

    @lombok.Getter @lombok.Setter
    public static class Payment implements com.raxim.myscoutee.domain.platform.api.DeploymentSettings.Payment {
        private String exchangeRateUrl;
        private String providerId;
        private String publicBaseUrl;
        private String merchantAccount;
        private EncryptedSecret credentialEnvelope;
        private String credentialMask;

    }

    @lombok.Getter @lombok.Setter
    public static class SocialLink {
        private String provider;
        private String label;
        private String url;
        private String icon;
        private String handle;

    }

    @lombok.Getter @lombok.Setter
    public static class PrivacyContact {
        private String dataControllerName;
        private String privacyContactEmail;

    }

    @lombok.Getter @lombok.Setter
    public static class Integration implements com.raxim.myscoutee.domain.platform.api.DeploymentSettings.Integration {
        private String publicBaseUrl;

    }

    @lombok.Getter @lombok.Setter
    public static class Firebase implements DeploymentView.FirebaseView {
        private String projectId;
        private Long revision;
        private boolean active;
        private Long authenticationTestedRevision;
        private String authenticationTestedAt;
        private Long messagingTestedRevision;
        private String messagingTestedAt;
        private String activatedAt;
        private FirebasePublicClient publicClient;
        private EncryptedSecret authenticationCredentialEnvelope;
        private EncryptedSecret messagingCredentialEnvelope;

        public void setAuthenticationTestedRevision(
                Long authenticationTestedRevision) {
            this.authenticationTestedRevision =
                    authenticationTestedRevision;
        }

        public void setAuthenticationTestedAt(
                String authenticationTestedAt) {
            this.authenticationTestedAt = authenticationTestedAt;
        }

        public void setMessagingTestedRevision(
                Long messagingTestedRevision) {
            this.messagingTestedRevision = messagingTestedRevision;
        }

        public void setAuthenticationCredentialEnvelope(
                EncryptedSecret authenticationCredentialEnvelope) {
            this.authenticationCredentialEnvelope = authenticationCredentialEnvelope;
        }

        public void setMessagingCredentialEnvelope(
                EncryptedSecret messagingCredentialEnvelope) {
            this.messagingCredentialEnvelope = messagingCredentialEnvelope;
        }
    }

    @lombok.Getter @lombok.Setter
    public static class FirebasePublicClient implements DeploymentView.ClientView {
        private String apiKey;
        private String authDomain;
        private String storageBucket;
        private String messagingSenderId;
        private String appId;
        private String measurementId;
        private String vapidKey;

    }

}
