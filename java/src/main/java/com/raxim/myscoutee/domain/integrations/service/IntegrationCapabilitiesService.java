package com.raxim.myscoutee.domain.integrations.service;

import java.util.ArrayList;
import java.util.List;

import org.springframework.security.core.Authentication;
import org.springframework.stereotype.Service;

import com.raxim.myscoutee.domain.integrations.dto.IntegrationClientDtos.IntegrationConnectDto;

/** Describes the authenticated integration, without probing any write endpoint. */
@Service
public class IntegrationCapabilitiesService extends IntegrationCapabilities {
    public IntegrationCapabilitiesService(java.util.Optional<IntegrationProductCapabilities> products,
            IntegrationRoleAccessService roles) {
        super(products, roles);
    }

    public IntegrationConnectDto describe(Authentication authentication) {
        var profile = profile(authentication);
        var client = clientDetails(authentication);
        String profileId = profile.getUserId();
        if (roles.privileged(profile)) {
            var operations = new ArrayList<String>();
            if (client.accessMode().allowsRead()) {
                if (roles.admin(profile)) operations.add("adminOverview");
                if (roles.operator(profile)) operations.addAll(List.of("operatorMeasurements", "operatorRevenueReports"));
            }
            return new IntegrationConnectDto(true, IntegrationTokens.MAX_BATCH_SIZE,
                    profileId, profile.getName(), null, null, List.copyOf(operations), List.of(), client.accessMode());
        }
        if (products.isPresent()) return products.get().describe(profile, client.accessMode());
        return new IntegrationConnectDto(true, IntegrationTokens.MAX_BATCH_SIZE,
                profileId, profile.getName(), org.springframework.util.StringUtils.hasText(profile.getWorkspaceGroupId())
                        ? profile.getWorkspaceGroupId() : null, null,
                client.accessMode().allowsRead() ? PERSONAL_READ_OPERATIONS : List.of(), List.of(), client.accessMode());
    }

    /** Scope the checked report permission to this call; the existing signer carries it across HTTP. */
    public <T> T withOperatorReportRead(Authentication authentication, java.util.function.Supplier<T> read) {
        requireRoleRead(authentication, "operator");
        var previous = org.springframework.security.core.context.SecurityContextHolder.getContext();
        var scoped = org.springframework.security.core.context.SecurityContextHolder.createEmptyContext();
        var authorities = new ArrayList<org.springframework.security.core.GrantedAuthority>(authentication.getAuthorities());
        authorities.add(new org.springframework.security.core.authority.SimpleGrantedAuthority(
                com.raxim.myscoutee.domain.operator.api.MeasurementReports.INTEGRATION_READ_AUTHORITY));
        var checked = org.springframework.security.authentication.UsernamePasswordAuthenticationToken.authenticated(
                authentication.getPrincipal(), null, authorities);
        checked.setDetails(authentication.getDetails());
        scoped.setAuthentication(checked);
        try {
            org.springframework.security.core.context.SecurityContextHolder.setContext(scoped);
            return read.get();
        } finally {
            org.springframework.security.core.context.SecurityContextHolder.setContext(previous);
        }
    }
}
