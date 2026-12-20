package com.raxim.myscoutee.microservices.transport.accounts;

import java.net.URI;
import java.time.Duration;
import com.raxim.myscoutee.domain.accounts.api.SelectedProfile;
import com.raxim.myscoutee.microservices.transport.common.RemoteReadTransport;
import com.raxim.myscoutee.microservices.transport.security.ActorDelegation;
import io.micrometer.core.instrument.MeterRegistry;
import tools.jackson.core.type.TypeReference;
import tools.jackson.databind.ObjectMapper;

public final class RemoteSelectedProfile extends RemoteReadTransport implements SelectedProfile, com.raxim.myscoutee.domain.accounts.api.CurrentProfile {
    private final ActorDelegation.Signer signer;
    public RemoteSelectedProfile(URI origin, String token, boolean allowHttp, Duration connectTimeout,
            Duration requestTimeout, ObjectMapper mapper, MeterRegistry metrics, ActorDelegation.Signer signer) {
        super(origin, token, allowHttp, connectTimeout, requestTimeout, mapper, metrics);
        this.signer = signer;
    }
    @Override public com.raxim.myscoutee.domain.accounts.dto.ProfileIdentityDto resolveSelectedIdentity(String requestedUserId) {
        var actor = SelectedProfileQueries.currentActor();
        return exchangeDelegated(signer, SelectedProfileQueries.AUDIENCE, SelectedProfileProtocol.PATH,
                SelectedProfileQueries.selection(requestedUserId), new TypeReference<SelectedProfileProtocol.Result>() {},
                "selected-profile.resolve", 16384,
                value -> Boolean.TRUE.equals(value.resolved()) && (value.identity() == null || value.identity().equals(actor.getProfileIdentity()))).identity();
    }
    @Override public com.raxim.myscoutee.domain.accounts.dto.DiscoveryProfileDto resolveCurrentUser(String requestedUserId) {
        var actor = SelectedProfileQueries.currentActor();
        return exchangeDelegated(signer, SelectedProfileQueries.AUDIENCE, SelectedProfileProtocol.DISCOVERY,
                SelectedProfileQueries.selection(requestedUserId), new TypeReference<SelectedProfileProtocol.DiscoveryResult>() {},
                "selected-profile.discovery", 1024 * 1024,
                value -> Boolean.TRUE.equals(value.resolved()) && (value.profile() == null || new com.raxim.myscoutee.domain.accounts.dto.ProfileIdentityDto(value.profile().userId(), value.profile().accountUserId(), value.profile().workspaceGroupId()).equals(actor.getProfileIdentity()))).profile();
    }
}
