package com.raxim.myscoutee.domain.platform.document;

import com.raxim.myscoutee.domain.platform.dto.EncryptedSecret;
import org.springframework.data.annotation.Id;
import org.springframework.data.mongodb.core.mapping.Document;

@Document(collection = "deploymentConfigurations")
@lombok.Getter @lombok.Setter
public class DeploymentConfiguration extends DeploymentDocument implements com.raxim.myscoutee.domain.platform.api.DeploymentSettings.Configuration {
    @Id
    private String id;
    private Payment payment;

    @lombok.Getter @lombok.Setter
    public static class Payment implements com.raxim.myscoutee.domain.platform.api.DeploymentSettings.Payment {
        private String exchangeRateUrl;
        private String providerId;
        private String publicBaseUrl;
        private String merchantAccount;
        private EncryptedSecret credentialEnvelope;
        private String credentialMask;

    }
}
