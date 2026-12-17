package com.raxim.myscoutee.domain.platform.service;

import com.google.firebase.messaging.*;
import com.raxim.myscoutee.domain.platform.api.FirebasePushDelivery.*;
import com.raxim.myscoutee.domain.platform.api.FirebaseRuntime;
import java.util.List;
import java.util.Map;
import org.junit.jupiter.api.Tag;
import org.junit.jupiter.api.Test;
import org.mockito.ArgumentCaptor;
import org.springframework.test.util.ReflectionTestUtils;

import static org.assertj.core.api.Assertions.*;
import static org.mockito.Mockito.*;

@Tag("standard")
class AppleFirebasePushDeliveryTest {
    private final FirebaseRuntime runtime = mock(FirebaseRuntime.class);
    private final FirebaseMessaging sdk = mock(FirebaseMessaging.class);
    private final AppleFirebasePushDelivery sender = new AppleFirebasePushDelivery(runtime);
    private final WebPush display = new WebPush("Message", "Hello, Zoë!", null, null, null, 0, "normal", "https://example.org/");

    @Test
    void firebaseAdminReceivesAnAlertForAppleAndOriginalWebPushForOtherClients() throws Exception {
        when(runtime.messaging()).thenReturn(sdk);
        var batch = mock(BatchResponse.class);
        var ok = mock(SendResponse.class);
        when(ok.isSuccessful()).thenReturn(true);
        when(batch.getSuccessCount()).thenReturn(1);
        when(batch.getResponses()).thenReturn(List.of(ok));
        when(sdk.sendEachForMulticast(any())).thenReturn(batch);
        for (var address : List.of("ios:iphone", "play")) {
            var tokens = List.of(address);
            var outcome = sender.sendMulticast(new PushMulticast(tokens, Map.of("url", "/game"), display), tokens);
            assertThat(outcome.successCount()).isOne();
            assertThat(outcome.responses().getFirst().successful()).isTrue();
        }
        var sent = ArgumentCaptor.forClass(MulticastMessage.class);
        verify(sdk, times(2)).sendEachForMulticast(sent.capture());
        var apple = sent.getAllValues().getFirst();
        assertThat(ReflectionTestUtils.getField(apple, "tokens")).isEqualTo(List.of("iphone"));
        assertThat(ReflectionTestUtils.getField(apple, "data")).isEqualTo(Map.of("url", "/game"));
        var config = ReflectionTestUtils.getField(apple, "apnsConfig");
        assertThat(ReflectionTestUtils.getField(config, "headers")).isEqualTo(
                Map.of("apns-priority", "10", "apns-push-type", "alert"));
        var payload = (Map<?, ?>) ReflectionTestUtils.getField(config, "payload");
        var aps = (Map<?, ?>) payload.get("aps");
        assertThat(aps.get("sound")).isEqualTo("default");
        assertThat(ReflectionTestUtils.getField(aps.get("alert"), "title")).isEqualTo("Message");
        assertThat(ReflectionTestUtils.getField(aps.get("alert"), "body")).isEqualTo("Hello, Zoë!");
        var play = sent.getAllValues().getLast();
        assertThat(ReflectionTestUtils.getField(play, "tokens")).isEqualTo(List.of("play"));
        assertThat(ReflectionTestUtils.getField(play, "apnsConfig")).isNull();
        assertThat(ReflectionTestUtils.getField(play, "webpushConfig")).isNotNull();
    }

    @Test
    void mixedProviderBatchDoesNotReachTheSdk() {
        for (var devices : List.of(List.of("ios:phone", "play"), List.of("play", "ios:phone"), List.of("hms:phone"))) {
            var message = new PushMulticast(devices, Map.of(), display);
            assertThatThrownBy(() -> sender.sendMulticast(message, devices)).isInstanceOf(IllegalArgumentException.class);
        }
        verifyNoInteractions(runtime);
    }
}
