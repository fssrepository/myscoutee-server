package com.raxim.myscoutee.domain.notifications.api;

import java.time.Instant;

public interface NotificationJobs extends ScheduledJobs {
    String RULE_EVENT_RANDOM_GROUPS = "event-random-groups";
    String RULE_EVENT_AUTO_INVITER = "event-auto-inviter";
    String RULE_EVENT_TOURNAMENT_REVIEW = "event-tournament-review";
    String RULE_EVENT_COUNTER_EXPIRY = "event-counter-expiry";
    String RULE_EVENT_CHECKOUT_BASKET_PURGE = "event-checkout-basket-purge";
    String RULE_PAYMENT_METHOD_EXPIRY = "payment-method-expiry";
    String RULE_AFFINITY_RECOMPUTE = "affinity-recompute";
    String RULE_AFFINITY_GRAPH_LAYOUT = "affinity-graph-layout";
    boolean hasEnabledScheduledEventRule();
    record RetryOutcome(String ruleKey, Instant originalStartedAt, int attemptCount, String status, String detail) {}
    void recordRetryOutcome(RetryOutcome outcome);
}
