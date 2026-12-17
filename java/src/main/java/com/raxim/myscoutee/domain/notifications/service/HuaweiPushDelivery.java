package com.raxim.myscoutee.domain.notifications.service;

import java.io.IOException;
import java.net.URI;
import java.net.URLEncoder;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.time.Instant;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

import com.raxim.myscoutee.common.config.mongo.MongoSessionMode;
import com.raxim.myscoutee.common.config.mongo.MongoSessionModeContext;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.beans.factory.annotation.Value;
import org.springframework.stereotype.Service;
import tools.jackson.databind.JsonNode;
import tools.jackson.databind.ObjectMapper;

/** HMS Core Push Kit v1 for Android. The outbox owns retries and device cleanup. */
@Service
public final class HuaweiPushDelivery {
    private static final URI TOKEN = URI.create("https://oauth-login.cloud.huawei.com/oauth2/v3/token");
    private static final URI PUSH = URI.create("https://push-api.cloud.huawei.com/v1/");
    private final String clientId;
    private final String secret;
    private final ObjectMapper json;
    private final HttpClient http;
    private String bearer;
    private Instant renewAt = Instant.MIN;

    @Autowired
    public HuaweiPushDelivery(@Value("${huawei.push.client-id:}") String clientId,
            @Value("${huawei.push.client-secret:}") String secret, ObjectMapper json) {
        this(clientId, secret, json, HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(4))
                .followRedirects(HttpClient.Redirect.NEVER).build());
    }

    HuaweiPushDelivery(String clientId, String secret, ObjectMapper json, HttpClient http) {
        this.clientId = clientId.trim();
        this.secret = secret.trim();
        this.json = json;
        this.http = http;
    }

    boolean available() {
        return MongoSessionModeContext.currentMode() != MongoSessionMode.DEMO
                && clientId.matches("[0-9]+") && !secret.isEmpty();
    }

    /** Returns only conclusively invalid members of the submitted batch. */
    Set<String> send(List<String> tokens, String title, String body) {
        if (!available()) {
            throw new IllegalStateException("Huawei Push Kit is unavailable for this deployment");
        }
        if (tokens.isEmpty() || tokens.size() > 500) throw new IllegalArgumentException("Invalid Push Kit batch");
        var notification = Map.of("title", title, "body", body,
                "click_action", Map.of("type", 3), "foreground_show", false);
        var message = Map.of("token", tokens, "android", Map.of("notification", notification));
        byte[] payload = json.writeValueAsBytes(Map.of("validate_only", false, "message", message));
        String access = accessToken();
        JsonNode response = post(HttpRequest.newBuilder(PUSH.resolve(clientId + "/messages:send"))
                .header("Content-Type", "application/json; charset=UTF-8")
                .header("Authorization", "Bearer " + access)
                .POST(HttpRequest.BodyPublishers.ofByteArray(payload)));
        String code = response.path("code").asString("");
        return switch (code) {
            case "80000000" -> Set.of();
            case "80300007" -> Set.copyOf(tokens);
            case "80100000" -> partial(tokens, response.path("msg").asString(""));
            default -> {
                if ("80200001".equals(code)) invalidate(access);
                throw new IllegalStateException("Huawei Push Kit rejected delivery, code "
                        + (code.matches("[0-9]{8}") ? code : "unknown"));
            }
        };
    }

    private Set<String> partial(List<String> tokens, String message) {
        try {
            var result = json.readTree(message);
            var invalid = new HashSet<String>();
            for (var entry : result.path("illegal_tokens")) invalid.add(entry.asString(""));
            if (!invalid.isEmpty() && invalid.size() == result.path("failure").asInt(-1)
                    && result.path("success").asInt(-1) == tokens.size() - invalid.size()
                    && new HashSet<>(tokens).containsAll(invalid)) return Set.copyOf(invalid);
        } catch (RuntimeException malformed) {
            // Provider response bodies can contain registration tokens.
        }
        throw new IllegalStateException("Invalid partial Huawei Push Kit response");
    }

    private synchronized String accessToken() {
        Instant now = Instant.now();
        if (bearer != null && now.isBefore(renewAt)) return bearer;
        String form = "grant_type=client_credentials&client_id=" + clientId
                + "&client_secret=" + URLEncoder.encode(secret, StandardCharsets.UTF_8);
        var response = post(HttpRequest.newBuilder(TOKEN)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .POST(HttpRequest.BodyPublishers.ofString(form)));
        String token = response.path("access_token").asString("");
        int expiresIn = response.path("expires_in").asInt(0);
        if (token.isBlank() || token.chars().anyMatch(Character::isISOControl) || expiresIn <= 0) {
            throw new IllegalStateException("Invalid Huawei OAuth response");
        }
        bearer = token;
        renewAt = now.plusSeconds(Math.max(0, expiresIn - 60));
        return bearer;
    }

    private synchronized void invalidate(String token) {
        if (token.equals(bearer)) bearer = null;
    }

    private JsonNode post(HttpRequest.Builder request) {
        try {
            var response = http.send(request.timeout(Duration.ofSeconds(10)).build(),
                    HttpResponse.BodyHandlers.limiting(HttpResponse.BodyHandlers.ofByteArray(), 1024 * 1024));
            if (response.statusCode() == 401) {
                synchronized (this) { bearer = null; }
            }
            if (response.statusCode() != 200) {
                throw new IOException();
            }
            return json.readTree(response.body());
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
            throw new IllegalStateException("Huawei Push Kit request interrupted");
        } catch (IOException | RuntimeException error) {
            throw new IllegalStateException("Huawei Push Kit request failed");
        }
    }
}
