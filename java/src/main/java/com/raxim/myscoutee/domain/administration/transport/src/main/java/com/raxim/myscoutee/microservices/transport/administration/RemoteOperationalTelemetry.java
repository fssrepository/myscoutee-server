package com.raxim.myscoutee.microservices.transport.administration;

import java.net.URI;
import java.time.Duration;
import java.util.List;
import com.raxim.myscoutee.domain.administration.api.OperationalTelemetry;
import com.raxim.myscoutee.microservices.transport.common.RemoteReadTransport;
import io.micrometer.core.instrument.MeterRegistry;
import tools.jackson.core.type.TypeReference;
import tools.jackson.databind.ObjectMapper;

/** Existing owner operation through bounded scoped HTTP. No automatic retries. */
public final class RemoteOperationalTelemetry extends RemoteReadTransport implements OperationalTelemetry {
    private final ObjectMapper mapper;
    public RemoteOperationalTelemetry(URI origin, String token, boolean allowHttp, Duration connectTimeout,
            Duration requestTimeout, ObjectMapper mapper, MeterRegistry metrics) {
        super(origin, token, allowHttp, connectTimeout, requestTimeout, mapper, metrics); this.mapper = mapper;
    }
    @Override public void signalProjectionInputs(ProjectionSignal signal) {
        var command = new OperationalTelemetryProtocol.Signal(signal);
        if (!OperationalTelemetryProtocol.valid(command)) throw new IllegalArgumentException("Projection inputs are required");
        // Unlike best-effort telemetry, the scheduled owner retains a failed signal for retry.
        exchange(OperationalTelemetryProtocol.SIGNAL, mapper.writeValueAsBytes(command),
                new TypeReference<OperationalTelemetryProtocol.Receipt>() {},
                "operational-telemetry.projection-inputs", 16384, value -> Boolean.TRUE.equals(value.handled()));
    }
    @Override public void record(String eventKey, String domain, String entityId, String actorUserId) {
        record(eventKey, domain, entityId, actorUserId, 1L, java.util.Map.of());
    }
    @Override public void record(String eventKey, String domain, String entityId, String actorUserId, long amount) {
        record(eventKey, domain, entityId, actorUserId, amount, java.util.Map.of());
    }
    @Override public void record(String eventKey, String domain, String entityId, String actorUserId, long amount, java.util.Map<String, String> tags) {
        var command = new OperationalTelemetryProtocol.Command(OperationalTelemetryProtocol.Scope.current(), eventKey, domain, entityId, actorUserId, amount, tags);
        TelemetryCommands.record(command, mapper, bytes ->
                exchange(OperationalTelemetryProtocol.PATH, bytes, new TypeReference<OperationalTelemetryProtocol.Receipt>() {},
                        "operational-telemetry.record", OperationalTelemetryProtocol.MAX_RESPONSE_BYTES,
                        value -> Boolean.TRUE.equals(value.handled())));
    }
}
