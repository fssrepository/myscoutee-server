package com.raxim.myscoutee.microservices.transport.notifications;

import com.raxim.myscoutee.domain.notifications.api.RoleNotifications.MemberRegistration;

public final class RoleNotificationsProtocol extends RolePublications {
    public static final String MEMBER = "/_internal/v1/notifications/roles/member";
    public static final String MODERATION = "/_internal/v1/notifications/roles/moderation";
    private RoleNotificationsProtocol() {}
    public record Member(MemberRegistration member) {}
    public record Moderation(String kind, String submissionId) {}
    public static String[] paths() { return new String[]{RELEASE,MEMBER,MODERATION}; }
    public static boolean valid(MemberRegistration member) {
        return member == null || bounded(member.userId()) && (member.email() == null || member.email().length() <= 320);
    }
    public static boolean kind(String value) { return "report-submitted".equals(value) || "feedback-submitted".equals(value); }
}
