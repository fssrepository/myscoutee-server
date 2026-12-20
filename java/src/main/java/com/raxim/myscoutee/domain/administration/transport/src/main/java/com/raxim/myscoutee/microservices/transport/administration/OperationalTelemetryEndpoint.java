package com.raxim.myscoutee.microservices.transport.administration;

import com.raxim.myscoutee.domain.administration.api.OperationalTelemetry;
import com.raxim.myscoutee.microservices.transport.common.ReadQueryBodies;
import jakarta.servlet.http.HttpServletRequest;
import org.springframework.http.*;
import org.springframework.web.bind.annotation.*;
import tools.jackson.databind.*;

@RestController
public final class OperationalTelemetryEndpoint {
    private final OperationalTelemetry owner;
    private static final ReadQueryBodies.OwnerRequests REQUESTS = new ReadQueryBodies.OwnerRequests(
            OperationalTelemetryProtocol.MAX_REQUEST_BYTES, true, "TELEMETRY_OUTCOME_UNKNOWN", OperationalTelemetryProtocol.Error::new);
    private final ObjectMapper mapper;
    public OperationalTelemetryEndpoint(OperationalTelemetry owner, ObjectMapper mapper) { this.owner = owner; this.mapper = mapper; }
    @PostMapping(value = OperationalTelemetryProtocol.SIGNAL, produces = "application/json")
    public ResponseEntity<?> signal(HttpServletRequest request) throws java.io.IOException {
        return REQUESTS.read(request, mapper, OperationalTelemetryProtocol.Signal.class, OperationalTelemetryProtocol::valid,
                command -> { owner.signalProjectionInputs(command.signal()); return new OperationalTelemetryProtocol.Receipt(true); });
    }
    @PostMapping(value = OperationalTelemetryProtocol.PATH, produces = "application/json")
    public ResponseEntity<?> project(HttpServletRequest request) throws java.io.IOException {
        return REQUESTS.read(request, mapper, OperationalTelemetryProtocol.Command.class, OperationalTelemetryProtocol::valid,
                command -> com.raxim.myscoutee.domain.platform.api.JobGroupContext.call(command.scope().active(), command.scope().groupId(),
                        () -> { owner.record(command.eventKey(), command.domain(), command.entityId(), command.actorUserId(), command.amount(), command.tags()); return new OperationalTelemetryProtocol.Receipt(true); }));
    }
}
