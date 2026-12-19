package com.raxim.myscoutee.domain.platform.service;

import java.security.SecureRandom;

import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.stereotype.Component;

import com.raxim.myscoutee.domain.platform.config.OperatorConfigurationProperties;
import com.raxim.myscoutee.domain.platform.document.DeploymentConfiguration;
import com.raxim.myscoutee.domain.platform.api.PaymentCredentialSecrets;
import com.raxim.myscoutee.domain.platform.dto.EncryptedSecret;

@Component
public class DeploymentConfigurationCrypto extends DeploymentSecrets implements PaymentCredentialSecrets {
    @Autowired
    public DeploymentConfigurationCrypto(OperatorConfigurationProperties properties) {
        super(properties);
    }

    DeploymentConfigurationCrypto(OperatorConfigurationProperties properties, SecureRandom secureRandom) {
        super(properties, secureRandom);
    }

    public String unavailableReason(DeploymentConfiguration configuration) {
        try {
            verifyKey();
            if (configuration == null) {
                return null;
            }
            DeploymentConfiguration.Payment payment = configuration.getPayment();
            if (payment != null && payment.getCredentialEnvelope() != null) {
                verify(
                        com.raxim.myscoutee.domain.payments.api.PaymentCredentialPurpose.credentialPurpose(
                                payment.getProviderId()),
                        payment.getCredentialEnvelope());
            }
            DeploymentConfiguration.Firebase firebase = configuration.getFirebase();
            if (firebase != null) {
                verify(
                        OperatorConfigurationService.FIREBASE_AUTHENTICATION_PURPOSE,
                        firebase.getAuthenticationCredentialEnvelope());
                verify(
                        OperatorConfigurationService.FIREBASE_MESSAGING_PURPOSE,
                        firebase.getMessagingCredentialEnvelope());
            }
            return null;
        } catch (IllegalStateException | IllegalArgumentException exception) {
            return exception.getMessage();
        }
    }

    @Override
    public String decryptPaymentCredential(String providerId, EncryptedSecret envelope) {
        return decrypt(com.raxim.myscoutee.domain.payments.api.PaymentCredentialPurpose.credentialPurpose(providerId), envelope);
    }
}
