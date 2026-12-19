package com.raxim.myscoutee.domain.email.config;

import org.springframework.boot.context.properties.ConfigurationProperties;

@ConfigurationProperties("email")
public class EmailProperties extends EmailProviderSettings {
    private Promotions promotions = new Promotions();

    public Promotions getPromotions() {
        return promotions;
    }

    public void setPromotions(Promotions promotions) {
        this.promotions = promotions == null ? new Promotions() : promotions;
    }

    public static class Promotions {
        private boolean enabled = true;
        private long schedulerPollDelayMs = 60_000L;
        private long planningDelayMs = 3_600_000L;
        private long deliveryDelayMs = 60_000L;
        private int deliveryBatchSize = 25;

        public boolean isEnabled() {
            return enabled;
        }

        public void setEnabled(boolean enabled) {
            this.enabled = enabled;
        }

        public long getSchedulerPollDelayMs() {
            return schedulerPollDelayMs;
        }

        public void setSchedulerPollDelayMs(long schedulerPollDelayMs) {
            this.schedulerPollDelayMs = schedulerPollDelayMs;
        }

        public long getPlanningDelayMs() {
            return planningDelayMs;
        }

        public void setPlanningDelayMs(long planningDelayMs) {
            this.planningDelayMs = planningDelayMs;
        }

        public long getDeliveryDelayMs() {
            return deliveryDelayMs;
        }

        public void setDeliveryDelayMs(long deliveryDelayMs) {
            this.deliveryDelayMs = deliveryDelayMs;
        }

        public int getDeliveryBatchSize() {
            return deliveryBatchSize;
        }

        public void setDeliveryBatchSize(int deliveryBatchSize) {
            this.deliveryBatchSize = deliveryBatchSize;
        }
    }
}
