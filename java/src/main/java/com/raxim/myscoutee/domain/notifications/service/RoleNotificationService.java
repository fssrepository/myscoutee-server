package com.raxim.myscoutee.domain.notifications.service;

import java.util.Map;

import org.springframework.stereotype.Service;

import com.raxim.myscoutee.domain.platform.api.OperatorNotificationSettings;
import com.raxim.myscoutee.domain.notifications.api.RoleNotifications;
import com.raxim.myscoutee.domain.notifications.api.NotificationDelivery;
import com.raxim.myscoutee.domain.accounts.api.AccountNotifications;
import com.raxim.myscoutee.domain.platform.api.AdministratorSettings;

/** Role events use the same durable outbox, inbox counters and delivery preferences as member events. */
@Service
public class RoleNotificationService extends RoleNotificationPublisher implements RoleNotifications {
    public RoleNotificationService(AccountNotifications accounts, OperatorNotificationSettings config,
            AdministratorSettings settings, NotificationDelivery outbox) {
        super(accounts, config, settings, outbox);
    }

    public void releaseAvailable(String version) {
        publish("release-available", version, true, false, "New MyScoutee version",
                "MyScoutee " + version + " is available. Review it before installing.",
                Map.of("releaseVersion", version), "updates", null);
    }

    public void memberJoined(MemberRegistration member) {
        if (member == null || member.operator() || settings.isAdminEmail(member.email())
                || member.workspaceProfile()) return;
        // A node-level alert needs neither an email/address nor the member's private profile.
        publish("node-member-joined", member.userId(), true, true, "New node member",
                "A new member completed registration on this node.", Map.of(), null, "stats");
    }

    public void moderationSubmitted(String kind, String submissionId) {
        boolean report = "report-submitted".equals(kind);
        if (!report && !"feedback-submitted".equals(kind)) throw new IllegalArgumentException("Unknown moderation event.");
        publish(kind, submissionId, false, true, report ? "New report" : "New feedback",
                report ? "A report is waiting for review." : "A member sent feedback.", Map.of(), null,
                report ? "reports" : "feedback");
    }
}
