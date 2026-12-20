package com.raxim.myscoutee.microservices.transport.administration;

public final class OperationalTelemetryProtocol extends TelemetryCommands {
    public static final String SIGNAL = PATH + "/projection-inputs";
    private OperationalTelemetryProtocol() {}
    public static String[] paths() { return new String[]{PATH, SIGNAL}; }
    public record Signal(com.raxim.myscoutee.domain.administration.api.OperationalTelemetry.ProjectionSignal signal) {}
    public static boolean valid(Signal value) {
        if (value == null || value.signal() == null) return false;
        var signal = value.signal();
        return signal.producer() != null && java.util.Set.of("affinity", "events", "notifications").contains(signal.producer())
                && signal.revisions() != null && !signal.revisions().isEmpty()
                && signal.revisions().entrySet().stream().allMatch(e -> e.getKey() != null && e.getValue() != null && e.getValue() > 0);
    }
}
