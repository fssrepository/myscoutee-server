package com.raxim.myscoutee.domain.email.service;

import static org.assertj.core.api.Assertions.assertThat;

import java.util.Map;

import org.junit.jupiter.api.Test;

@org.junit.jupiter.api.Tag("standard")
class PromotionalEmailPlannerServiceTest {
    @Test
    void springCampaignCalendar() {
        var start = java.time.ZonedDateTime.parse("2025-02-01T00:00:00Z");
        Map.of("L * *", 28, "LW * *", 28, "1W * *", 3, "* * MON#2", 10, "* * 7", 2, "10 * MON", 10, "* * 5L", 28).forEach((days, day) -> {
            var cron = org.springframework.scheduling.support.CronExpression.parse("0 0 9 " + days);
            assertThat(cron.next(start)).as(days).isEqualTo(start.withDayOfMonth(day).withHour(9));
        });
    }

    @Test
    void preservesCampaignSpecificCtaLabels() {
        assertThat(PromotionalEmailPlannerService.brandedCtaLabel(
                Map.of(
                        "ctaLabel", "Open",
                        "cta_label", "Complete my profile"),
                "Community Hub"))
                .isEqualTo("Complete my profile");
    }

    @Test
    void expandsOnlyTheGenericOpenCtaWithTheDeploymentBrand() {
        assertThat(PromotionalEmailPlannerService.brandedCtaLabel(
                Map.of(
                        "ctaLabel", "Open",
                        "cta_label", "Open"),
                "Community Hub"))
                .isEqualTo("Open Community Hub");
    }
}
