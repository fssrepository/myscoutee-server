package com.raxim.myscoutee.domain.platform.api;
import java.time.Duration;
public interface JobSchedulingPolicy extends SchedulingPolicy {
    long jobWorkerPollDelayMs(long fallback);
    int jobBatchSize(int fallback);
    Duration jobLeaseDuration(Duration fallback);
    long eventSchedulerPollDelayMs(long fallback);
    long autoInviterCadenceMs(long fallback);
    Duration userChangedDebounce(Duration fallback);
    Duration eventChangedDebounce(Duration fallback);
    Duration eventMembersChangedDebounce(Duration fallback);
    Duration assetChangedDebounce(Duration fallback);
    Duration assetRequestsChangedDebounce(Duration fallback);
    Duration configChangedDebounce(Duration fallback);
}
