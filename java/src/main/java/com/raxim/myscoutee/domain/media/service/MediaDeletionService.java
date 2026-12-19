package com.raxim.myscoutee.domain.media.service;

import java.time.Instant;
import java.util.*;
import org.springframework.data.domain.Sort;
import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.data.mongodb.core.query.Criteria;
import org.springframework.data.mongodb.core.query.Query;
import org.springframework.data.mongodb.core.query.Update;
import org.springframework.stereotype.Service;
import com.raxim.myscoutee.domain.media.api.*;
import com.raxim.myscoutee.domain.media.config.MediaStorageProperties;
import com.raxim.myscoutee.domain.media.document.MediaDeletion;
import com.raxim.myscoutee.domain.platform.api.JobGroupContext;

@Service
public class MediaDeletionService extends MediaDeletionProcessor {
    public MediaDeletionService(MongoTemplate mongo, MediaObjectStoreClient objects, MediaStorageProperties properties) {
        super(mongo, objects, properties, true);
    }

    private com.raxim.myscoutee.common.delivery.OutboundRetryQueue retries;
    @org.springframework.beans.factory.annotation.Autowired
    void registerRetries(com.raxim.myscoutee.common.delivery.OutboundRetryWorker worker,
            com.raxim.myscoutee.common.config.mongo.MongoChangeStreamService changes) {
        retries = worker.register("mediaDeletionRetries", "media-deletion", task -> JobGroupContext.run(
                (String) task.request().get("baseGroupId"), () -> {
                    String batch = (String) task.request().get("batch");
                    process(Instant.now(), batch, null);
                    var remaining = mongo.find(Query.query(Criteria.where("retryTaskId").is(batch)), MediaDeletion.class);
                    if (remaining.stream().anyMatch(item -> "retry".equals(item.status()) || "processing".equals(item.status())))
                        throw new IllegalStateException("Media deletion incomplete");
                    if (remaining.stream().anyMatch(item -> "failed".equals(item.status())))
                        throw new com.raxim.myscoutee.common.delivery.OutboundRetryQueue.PermanentFailure("Media deletion rejected");
                }), task -> {
                    if (!"failed".equals(task.status())) return;
                    mongo.updateMulti(Query.query(Criteria.where("retryTaskId").is(task.request().get("batch"))
                                    .and("status").in("retry", "processing")),
                            new Update().set("status", "failed").set("lastError", task.lastError())
                                    .unset("nextAttemptAt").unset("claim"), MediaDeletion.class);
                });
        changes.watch("media-deletion-failure-handoff", Set.of("mediaDeletions"), Set.of("status", "nextAttemptAt"), this::handoffFailures);
    }
    private Instant handoffFailures() {
        Instant now = Instant.now();
        mongo.updateMulti(Query.query(Criteria.where("status").is("processing").and("nextAttemptAt").lte(now)
                        .and("attempts").lt(MAX_ATTEMPTS)), new Update().set("status", "retry").set("lastError", "OutcomeUnknown").unset("claim"), MediaDeletion.class);
        mongo.updateMulti(Query.query(Criteria.where("status").in("retry", "processing").and("nextAttemptAt").lte(now)
                        .and("attempts").gte(MAX_ATTEMPTS)), new Update().set("status", "failed").set("lastError", "OutcomeUnknown")
                        .unset("nextAttemptAt").unset("claim"), MediaDeletion.class);
        var failed = mongo.find(Query.query(Criteria.where("status").is("retry")).limit(BATCH_SIZE), MediaDeletion.class);
        var batches = new LinkedHashMap<String, List<MediaDeletion>>();
        for (var item : failed) {
            String batch = item.retryTaskId();
            if (batch == null) {
                batch = "legacy:" + item.id() + ":" + item.createdAt();
                mongo.updateFirst(Query.query(Criteria.where("_id").is(item.id()).and("retryTaskId").is(null)),
                        new Update().set("retryTaskId", batch), MediaDeletion.class);
            }
            batches.computeIfAbsent(batch, ignored -> new ArrayList<>()).add(item);
        }
        batches.forEach((batch, items) -> {
            if (retries.contains(batch)) return;
            var first = items.getFirst();
            var jobs = first.retryJobStartedAtIso() == null ? List.<com.raxim.myscoutee.common.delivery.OutboundRetryTask.JobRun>of()
                    : List.of(new com.raxim.myscoutee.common.delivery.OutboundRetryTask.JobRun(MediaDeletionQueue.KEY,
                            first.baseGroupId(), first.retryJobStartedAtIso()));
            retries.failed(batch, Map.of("batch", batch, "baseGroupId", first.baseGroupId() == null ? "" : first.baseGroupId()), jobs,
                    new IllegalStateException("Media deletion failed"), now, Math.max(1, items.stream().mapToInt(MediaDeletion::attempts).max().orElse(1)));
        });
        var next = mongo.findOne(Query.query(Criteria.where("status").is("processing"))
                .with(Sort.by("nextAttemptAt")).limit(1), MediaDeletion.class);
        return next == null ? null : next.nextAttemptAt();
    }
}
