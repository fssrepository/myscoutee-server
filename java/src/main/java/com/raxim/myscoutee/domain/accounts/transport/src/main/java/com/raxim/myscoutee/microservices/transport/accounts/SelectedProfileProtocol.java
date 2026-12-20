package com.raxim.myscoutee.microservices.transport.accounts;



public final class SelectedProfileProtocol extends SelectedProfileQueries {
    public static final String DISCOVERY = PATH + "/discovery";
    public static String[] paths() { return new String[]{PATH, DISCOVERY}; }
    public record DiscoveryResult(Boolean resolved, com.raxim.myscoutee.domain.accounts.dto.DiscoveryProfileDto profile) {}
    private SelectedProfileProtocol() {}
}
