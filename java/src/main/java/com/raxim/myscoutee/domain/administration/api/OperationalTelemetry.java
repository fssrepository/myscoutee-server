package com.raxim.myscoutee.domain.administration.api;

public interface OperationalTelemetry extends TelemetryRecords {
    enum ProjectionInput { DERIVED, QUEUES }
    /** Coalesced owner-job notification; acknowledged only after the admin signal is persisted. */
    record ProjectionSignal(String producer, java.util.Map<ProjectionInput, Long> revisions) {}
    void signalProjectionInputs(ProjectionSignal signal);
}
