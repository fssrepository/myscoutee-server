package com.raxim.myscoutee.domain.platform.service;

import com.raxim.myscoutee.domain.platform.mapper.OperatorConfigurationMapper;
import com.raxim.myscoutee.domain.payments.api.PaymentProviders;
import com.raxim.myscoutee.domain.platform.service.DeploymentConfigurationCrypto;
import com.raxim.myscoutee.domain.platform.service.DeploymentFirebaseRuntime;
import com.raxim.myscoutee.domain.platform.service.OperatorFirebaseCapabilityClient;
import java.time.Clock;
import java.util.List;
import java.util.Locale;
import java.util.Objects;
import java.util.regex.Pattern;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.cache.annotation.CacheEvict;
import org.springframework.http.HttpStatus;
import org.springframework.stereotype.Service;
import org.springframework.util.StringUtils;
import org.springframework.web.server.ResponseStatusException;
import com.raxim.myscoutee.common.config.mongo.MongoSessionMode;
import com.raxim.myscoutee.common.config.mongo.MongoSessionModeContext;
import com.raxim.myscoutee.domain.platform.document.DeploymentConfiguration;
import com.raxim.myscoutee.domain.platform.dto.OperatorConfigurationDtos.DeploymentPublicConfigurationDto;
import com.raxim.myscoutee.domain.platform.dto.DeploymentDtos.DeploymentSocialLinkDto;
import com.raxim.myscoutee.domain.platform.dto.OperatorConfigurationDtos.OperatorConfigurationDto;
import com.raxim.myscoutee.domain.platform.dto.OperatorConfigurationDtos.OperatorConfigurationUpdateDto;
import com.raxim.myscoutee.domain.platform.dto.OperatorConfigurationDtos.PaymentProviderDto;
import com.raxim.myscoutee.domain.platform.dto.OperatorConfigurationDtos.PaymentUpdateDto;
import com.raxim.myscoutee.domain.platform.repository.DeploymentConfigurationRepository;
import com.raxim.myscoutee.domain.platform.service.AppSettingsService;

@Service
public class OperatorConfigurationService
        extends DeploymentOperations<DeploymentConfiguration, OperatorConfigurationMapper, DeploymentConfigurationCrypto>
        implements com.raxim.myscoutee.domain.platform.api.DeploymentConfigurationManagement<
                DeploymentPublicConfigurationDto, OperatorConfigurationDto, OperatorConfigurationUpdateDto> {
    private com.raxim.myscoutee.domain.payments.api.ExchangeRateConfiguration exchangeRateSource;

    @org.springframework.beans.factory.annotation.Autowired
    void setExchangeRateSource(com.raxim.myscoutee.domain.payments.api.ExchangeRateConfiguration exchangeRateSource) {
        this.exchangeRateSource = exchangeRateSource;
    }
    private static final int PROVIDER_ID_MAX = 64;
    private static final int PAYMENT_MERCHANT_ACCOUNT_MAX = 254;
    private static final int PAYMENT_CREDENTIAL_MAX = 16384;
    private static final Pattern PAYMENT_MERCHANT_EMAIL_PATTERN =
            Pattern.compile("^[^\\s@]++@[^\\s@][^\\s@.]*+\\.[^\\s@]++$");
    private final AppSettingsService appSettingsService;
    private final PaymentProviders paymentProviderService;
    @Autowired
    public OperatorConfigurationService(
            DeploymentConfigurationRepository repository,
            AppSettingsService appSettingsService,
            PaymentProviders paymentProviderService,
            OperatorConfigurationMapper mapper,
            DeploymentConfigurationCrypto crypto,
            OperatorFirebaseCapabilityClient firebaseCapabilityClient,
            DeploymentFirebaseRuntime firebaseRuntime) {
        this(
                repository,
                appSettingsService,
                paymentProviderService,
                mapper,
                crypto,
                Clock.systemUTC(),
                firebaseCapabilityClient,
                firebaseRuntime);
    }

    OperatorConfigurationService(
            DeploymentConfigurationRepository repository,
            AppSettingsService appSettingsService,
            PaymentProviders paymentProviderService,
            OperatorConfigurationMapper mapper,
            DeploymentConfigurationCrypto crypto,
            Clock clock) {
        this(
                repository,
                appSettingsService,
                paymentProviderService,
                mapper,
                crypto,
                clock,
                unavailableFirebaseCapabilityClient(),
                null);
    }

    OperatorConfigurationService(
            DeploymentConfigurationRepository repository,
            AppSettingsService appSettingsService,
            PaymentProviders paymentProviderService,
            OperatorConfigurationMapper mapper,
            DeploymentConfigurationCrypto crypto,
            Clock clock,
            OperatorFirebaseCapabilityClient firebaseCapabilityClient) {
        this(
                repository,
                appSettingsService,
                paymentProviderService,
                mapper,
                crypto,
                clock,
                firebaseCapabilityClient,
                null);
    }

    OperatorConfigurationService(
            DeploymentConfigurationRepository repository,
            AppSettingsService appSettingsService,
            PaymentProviders paymentProviderService,
            OperatorConfigurationMapper mapper,
            DeploymentConfigurationCrypto crypto,
            Clock clock,
            OperatorFirebaseCapabilityClient firebaseCapabilityClient,
            DeploymentFirebaseRuntime firebaseRuntime) {
        super(repository, mapper, crypto, clock, firebaseCapabilityClient, firebaseRuntime);
        this.appSettingsService = Objects.requireNonNull(appSettingsService);
        this.paymentProviderService = Objects.requireNonNull(paymentProviderService);
    }

    public DeploymentPublicConfigurationDto publicConfiguration() {
        MongoSessionMode mode = MongoSessionModeContext.currentMode();
        synchronized (modeLocks.get(mode)) {
            return mapper.toPublicConfiguration(loadPersisted());
        }
    }

    public OperatorConfigurationDto configuration() {
        MongoSessionMode mode = MongoSessionModeContext.currentMode();
        synchronized (modeLocks.get(mode)) {
            DeploymentConfiguration configuration = loadPersisted();
            List<PaymentProviderDto> providers;
            String unavailableReason = crypto.unavailableReason(configuration);
            try {
                providers = paymentProviderService.availableProviders();
            } catch (RuntimeException exception) {
                providers = List.of();
                unavailableReason = appendReason(
                        unavailableReason,
                        "Payment provider catalog is unavailable: "
                                + safeMessage(exception));
            }
            return mapper.toOperatorConfiguration(
                    configuration,
                    providers,
                    appSettingsService.adminEmails(),
                    unavailableReason);
        }
    }

    @CacheEvict(value = "deployment_integration", allEntries = true)
    public OperatorConfigurationDto update(OperatorConfigurationUpdateDto request) {
        MongoSessionMode mode = MongoSessionModeContext.currentMode();
        synchronized (modeLocks.get(mode)) {
            if (request == null || request.branding() == null) {
                throw badRequest("Branding configuration is required.");
            }
            List<String> adminEmails = normalizeAdminEmails(
                    request.adminEmails());
            List<DeploymentSocialLinkDto> socialLinks =
                    normalizeSocialLinks(request.socialLinks());
            DeploymentConfiguration configuration = loadPersisted();
            String cryptoGap = crypto.unavailableReason(configuration);
            if (StringUtils.hasText(cryptoGap)) {
                throw new ResponseStatusException(
                        HttpStatus.SERVICE_UNAVAILABLE,
                        cryptoGap);
            }
            List<PaymentProviderDto> providers;
            try {
                providers = paymentProviderService.availableProviders();
            } catch (RuntimeException exception) {
                throw new ResponseStatusException(
                        HttpStatus.SERVICE_UNAVAILABLE,
                        "Payment provider catalog is unavailable: "
                                + safeMessage(exception),
                        exception);
            }
            applyBranding(configuration, request.branding());
            applyPrivacyContact(configuration, request.privacyContact());
            applySocialLinks(configuration, socialLinks);
            applyIntegration(configuration, request.integration());
            applyPayment(configuration, request.payment(), providers);
            applyFirebase(configuration, request.firebase());
            configuration.setSchemaVersion(DeploymentConfiguration.SCHEMA_VERSION);
            configuration.setUpdatedAt(clock.instant().toString());
            DeploymentConfiguration saved = saveUpdate(configuration);
            refreshFirebaseRuntime();
            List<String> savedAdminEmails =
                    appSettingsService.updateAdminEmails(adminEmails);
            return mapper.toOperatorConfiguration(
                    saved,
                    providers,
                    savedAdminEmails,
                    null);
        }
    }

    public OperatorConfigurationDto activateFirebase() {
        MongoSessionMode mode = MongoSessionModeContext.currentMode();
        synchronized (modeLocks.get(mode)) {
            if (mode == MongoSessionMode.DEMO) {
                throw new ResponseStatusException(
                        HttpStatus.CONFLICT,
                        "Live Firebase activation is unavailable in Explore/demo mode.");
            }
            DeploymentConfiguration configuration = loadPersisted();
            String cryptoGap = crypto.unavailableReason(configuration);
            if (StringUtils.hasText(cryptoGap)) {
                throw new ResponseStatusException(
                        HttpStatus.SERVICE_UNAVAILABLE,
                        cryptoGap);
            }
            DeploymentConfiguration.Firebase firebase =
                    configuration.getFirebase();
            long revision = firebaseRevision(firebase);
            if (!completePublicFirebaseConfiguration(firebase)
                    || firebase.getAuthenticationCredentialEnvelope() == null
                    || firebase.getMessagingCredentialEnvelope() == null
                    || !Long.valueOf(revision).equals(
                            firebase.getAuthenticationTestedRevision())
                    || !Long.valueOf(revision).equals(
                            firebase.getMessagingTestedRevision())) {
                throw new ResponseStatusException(
                        HttpStatus.CONFLICT,
                        "Save the complete Firebase client configuration and "
                                + "successfully test authentication and messaging "
                                + "before activation.");
            }
            List<PaymentProviderDto> providers =
                    availablePaymentProviders();
            firebase.setActive(true);
            firebase.setActivatedAt(clock.instant().toString());
            configuration.setUpdatedAt(clock.instant().toString());
            DeploymentConfiguration saved = saveUpdate(configuration);
            refreshFirebaseRuntime();
            return mapper.toOperatorConfiguration(
                    saved,
                    providers,
                    appSettingsService.adminEmails(),
                    null);
        }
    }

    private List<PaymentProviderDto> availablePaymentProviders() {
        try {
            return paymentProviderService.availableProviders();
        } catch (RuntimeException exception) {
            throw new ResponseStatusException(
                    HttpStatus.SERVICE_UNAVAILABLE,
                    "Payment provider catalog is unavailable: "
                            + safeMessage(exception),
                    exception);
        }
    }

    @Override
    DeploymentConfiguration requireCompleteSeed(DeploymentConfiguration configuration) {
        if (configuration.getPayment() == null) {
            throw unavailable("Deployment configuration seed is incomplete or unsupported.");
        }
        super.requireCompleteSeed(configuration);
        DeploymentConfiguration.Payment payment = configuration.getPayment();
        if (payment.getCredentialEnvelope() != null
                && (!StringUtils.hasText(payment.getProviderId())
                        || !StringUtils.hasText(payment.getPublicBaseUrl())
                        || !StringUtils.hasText(payment.getCredentialMask())
                        || ("barion".equals(normalizeProvider(
                                payment.getProviderId()))
                                && !StringUtils.hasText(
                                        payment.getMerchantAccount())))) {
            throw unavailable(
                    "Deployment payment configuration is incomplete.");
        }
        return configuration;
    }

    private void applyPayment(
            DeploymentConfiguration configuration,
            PaymentUpdateDto request,
            List<PaymentProviderDto> providers) {
        if (request == null) {
            return;
        }
        if (request.providerId() != null
                && request.providerId().trim().length() > PROVIDER_ID_MAX) {
            throw badRequest("Payment provider id is too long.");
        }
        DeploymentConfiguration.Payment payment = configuration.getPayment();
        if (request.exchangeRateUrl() != null) {
            try { payment.setExchangeRateUrl(exchangeRateSource.validate(request.exchangeRateUrl())); }
            catch (IllegalArgumentException error) { throw badRequest(error.getMessage()); }
        }
        String previousProvider = normalizeProvider(payment.getProviderId());
        String provider;
        try {
            provider = paymentProviderService.requireAvailable(
                    request.providerId(),
                    providers);
        } catch (IllegalArgumentException exception) {
            throw badRequest(exception.getMessage());
        }

        String credential = optionalSecret(
                request.credential(),
                "Payment credential",
                PAYMENT_CREDENTIAL_MAX);
        String publicBaseUrl = request.publicBaseUrl() == null
                ? optionalTrimmed(
                        payment.getPublicBaseUrl(),
                        "Payment public base URL",
                        PUBLIC_BASE_URL_MAX)
                : publicBaseUrl(
                        request.publicBaseUrl(),
                        "Payment public base URL");
        String merchantAccount = request.merchantAccount() == null
                ? optionalTrimmed(
                        payment.getMerchantAccount(),
                        "Payment merchant account",
                        PAYMENT_MERCHANT_ACCOUNT_MAX)
                : optionalTrimmed(
                        request.merchantAccount(),
                        "Payment merchant account",
                        PAYMENT_MERCHANT_ACCOUNT_MAX);
        if ("barion".equals(provider)
                && StringUtils.hasText(merchantAccount)
                && !PAYMENT_MERCHANT_EMAIL_PATTERN
                        .matcher(merchantAccount)
                        .matches()) {
            throw badRequest("Barion merchant account must be an e-mail address.");
        }
        if (StringUtils.hasText(credential) && !StringUtils.hasText(provider)) {
            throw badRequest(
                    "A payment provider must be selected before its credential is saved.");
        }
        boolean providerChanged = !Objects.equals(previousProvider, provider);
        boolean willHaveCredential = StringUtils.hasText(provider)
                && (StringUtils.hasText(credential)
                        || (!providerChanged
                                && payment.getCredentialEnvelope() != null));
        if (willHaveCredential && !StringUtils.hasText(publicBaseUrl)) {
            throw badRequest(
                    "A public deployment URL is required while a payment credential is registered.");
        }
        if (willHaveCredential
                && "barion".equals(provider)
                && !StringUtils.hasText(merchantAccount)) {
            throw badRequest(
                    "A Barion merchant account is required while its credential is registered.");
        }

        payment.setProviderId(provider);
        if (!StringUtils.hasText(provider)) {
            payment.setPublicBaseUrl(null);
            payment.setMerchantAccount(null);
            payment.setCredentialEnvelope(null);
            payment.setCredentialMask(null);
        } else {
            payment.setPublicBaseUrl(publicBaseUrl);
            payment.setMerchantAccount(merchantAccount);
            if (StringUtils.hasText(credential)) {
                payment.setCredentialEnvelope(crypto.encrypt(
                        com.raxim.myscoutee.domain.payments.api.PaymentCredentialPurpose.credentialPurpose(provider),
                        credential));
                payment.setCredentialMask(maskCredential(credential));
            } else if (providerChanged) {
                payment.setCredentialEnvelope(null);
                payment.setCredentialMask(null);
            }
        }
    }

    private String normalizeProvider(String value) {
        return StringUtils.hasText(value)
                ? value.trim().toLowerCase(Locale.ROOT)
                : null;
    }

    private String maskCredential(String credential) {
        String normalized = credential == null ? "" : credential.trim();
        if (normalized.length() <= 4) {
            return "••••";
        }
        return "••••" + normalized.substring(normalized.length() - 4);
    }

}
