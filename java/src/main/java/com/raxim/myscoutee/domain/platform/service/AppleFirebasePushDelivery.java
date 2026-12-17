package com.raxim.myscoutee.domain.platform.service;

import java.util.List;

import com.google.firebase.messaging.ApnsConfig;
import com.google.firebase.messaging.Aps;
import com.google.firebase.messaging.ApsAlert;
import com.google.firebase.messaging.FirebaseMessagingException;
import com.google.firebase.messaging.MulticastMessage;
import com.raxim.myscoutee.domain.accounts.api.PushDestination;
import com.raxim.myscoutee.domain.platform.api.FirebaseRuntime;
import org.springframework.context.annotation.Primary;
import org.springframework.stereotype.Service;

/** Adds APNs alerts at the existing Firebase owner, including for the split deployment. */
@Service
@Primary
public class AppleFirebasePushDelivery extends DefaultFirebasePushDelivery {
    private final FirebaseRuntime runtime;

    public AppleFirebasePushDelivery(FirebaseRuntime runtime) {
        super(runtime);
        this.runtime = runtime;
    }

    @Override
    public FirebaseBatchSendResult sendMulticast(PushMulticast message, List<String> tokens) {
        if (!message.tokens().equals(tokens)) throw new IllegalArgumentException("Mismatched push recipients");
        var devices = tokens.stream().map(PushDestination::fromAddress).toList();
        if (devices.stream().allMatch(device -> device.provider() == PushDestination.Provider.FIREBASE)) {
            return super.sendMulticast(message, tokens);
        }
        var alert = ApsAlert.builder().setTitle(message.webPush().title()).setBody(message.webPush().body()).build();
        var apns = ApnsConfig.builder().putHeader("apns-push-type", "alert").putHeader("apns-priority", "10")
                .setAps(Aps.builder().setAlert(alert).setSound("default").build()).build();
        var request = MulticastMessage.builder().putAllData(message.data()).setApnsConfig(apns);
        for (var device : devices) {
            if (device.provider() != PushDestination.Provider.IOS || device.token().isBlank()) {
                throw new IllegalArgumentException("Invalid iOS device batch");
            }
            request.addToken(device.token());
        }
        try {
            var result = runtime.messaging().sendEachForMulticast(request.build());
            var statuses = result.getResponses().stream().map(response -> {
                if (response.isSuccessful()) return FirebaseTokenSendResult.success();
                var error = response.getException();
                var code = error == null ? null : error.getMessagingErrorCode();
                return new FirebaseTokenSendResult(false, code == null ? null : code.name());
            }).toList();
            return new FirebaseBatchSendResult(result.getSuccessCount(), result.getFailureCount(), statuses);
        } catch (FirebaseMessagingException failed) {
            throw new DeliveryFailed(failed);
        }
    }
}
