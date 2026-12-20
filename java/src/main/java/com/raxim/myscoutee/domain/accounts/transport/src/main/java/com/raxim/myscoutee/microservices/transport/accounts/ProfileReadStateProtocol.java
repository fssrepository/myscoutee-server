package com.raxim.myscoutee.microservices.transport.accounts;

import java.util.Collection;

public final class ProfileReadStateProtocol extends ProfileReadStateQueries {
    public static final String EVICT = "/_internal/v1/accounts/profile-read-state/evict";
    private ProfileReadStateProtocol() {}
    public static String[] paths() { return new String[]{COUNTERS, EVICT}; }
    public record Eviction(Collection<String> userIds) {}
    public record Receipt(Boolean accepted) {}
    public static boolean valid(Eviction query) {
        return query != null && (query.userIds() == null || (query.userIds().size() <= 512 && query.userIds().stream().allMatch(ProfileReadStateProtocol::id)));
    }
}
