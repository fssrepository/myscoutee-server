package com.raxim.myscoutee.domain.accounts.api;

/**
 * AccountNotifications carries one opaque delivery address per device. Qualify Huawei and iOS
 * addresses at that boundary, keeping existing Android and web addresses and queued hashes stable.
 * The database and each provider API use the original, unqualified tokens.
 */
public record PushDestination(Provider provider, String token) {
    public enum Provider { FIREBASE, HUAWEI, IOS }
    public static final String HUAWEI_PLATFORM = "huawei-native";
    public static final String IOS_PLATFORM = "ios-native";
    private static final String IOS = "ios:";
    private static final String HMS = "hms:";

    public static PushDestination of(String firebase, String huawei) {
        String fcm = firebase == null ? "" : firebase.trim();
        String hms = huawei == null ? "" : huawei.trim();
        if ((!fcm.isEmpty() && !hms.isEmpty()) || fcm.startsWith(HMS) || fcm.startsWith(IOS)
                || hms.length() > 8192 - HMS.length()) {
            throw new IllegalArgumentException("Invalid device push destination");
        }
        return hms.isEmpty() ? new PushDestination(Provider.FIREBASE, fcm)
                : new PushDestination(Provider.HUAWEI, hms);
    }

    public static PushDestination fromAddress(String address) {
        if (address != null && address.startsWith(IOS)) {
            return new PushDestination(Provider.IOS, address.substring(IOS.length()));
        }
        return address != null && address.startsWith(HMS)
                ? of(null, address.substring(HMS.length())) : of(address, null);
    }

    public String address() {
        return switch (provider) {
            case IOS -> IOS + token;
            case HUAWEI -> HMS + token;
            case FIREBASE -> token;
        };
    }

    // Only the internal delivery plan qualifies iOS addresses. Registration and
    // opt-out continue to use the ordinary FCM token supplied by the device.
    public static String deliveryAddress(String platform, String address) {
        if (!IOS_PLATFORM.equals(platform) || address.isBlank()) return address;
        return new PushDestination(Provider.IOS, address).address();
    }

    @Override public String toString() { return provider.name(); }
}
