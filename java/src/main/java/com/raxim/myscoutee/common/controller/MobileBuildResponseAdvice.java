package com.raxim.myscoutee.common.controller;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.NoSuchFileException;
import java.nio.file.Path;
import java.util.Map;
import java.util.Properties;
import java.util.regex.Pattern;

import org.springframework.beans.factory.annotation.Value;
import org.springframework.core.MethodParameter;
import org.springframework.http.HttpHeaders;
import org.springframework.http.MediaType;
import org.springframework.http.converter.HttpMessageConverter;
import org.springframework.http.server.ServerHttpRequest;
import org.springframework.http.server.ServerHttpResponse;
import org.springframework.web.bind.annotation.RestControllerAdvice;
import org.springframework.web.servlet.mvc.method.annotation.ResponseBodyAdvice;

/** Advertise only published builds on ordinary WebView responses, including restored sessions. */
@RestControllerAdvice
public class MobileBuildResponseAdvice implements ResponseBodyAdvice<Object> {
    private static final Pattern CLIENT = Pattern.compile(
            "(?:^| )MyScouteeMobile/(Android|iOS) MyScouteeBuild/(apk|play|huawei|ios)/([1-9][0-9]{0,9})$");
    private final Map<String, Integer> defaults;
    private final Path overrides;
    private final Properties published = new Properties();
    private long checkedAt = System.nanoTime() - 5_000_000_000L;

    public MobileBuildResponseAdvice(
            @Value("${mobile.build.apk}") int apk,
            @Value("${mobile.build.play}") int play,
            @Value("${mobile.build.huawei}") int huawei,
            @Value("${mobile.build.ios}") int ios,
            @Value("${mobile.build.file:/etc/myscoutee/update/mobile-builds.properties}") Path overrides) {
        this.overrides = overrides;
        defaults = Map.of("apk", apk, "play", play, "huawei", huawei, "ios", ios);
    }

    // A partial deployment atomically replaces the file in the existing read-only mount.
    // Only mobile traffic triggers a refresh, at most once every five seconds.
    synchronized int latest(String channel, long now) {
        if (now - checkedAt >= 5_000_000_000L) {
            checkedAt = now;
            published.clear();
            try (var input = Files.newInputStream(overrides)) {
                published.load(input);
            } catch (NoSuchFileException ignored) {
                // Initial installations use the per-channel environment defaults.
            } catch (IOException | IllegalArgumentException ignored) {
                published.clear();
            }
        }
        String value = published.getProperty(channel);
        if (value == null) return defaults.get(channel);
        try {
            return Integer.parseInt(value);
        } catch (NumberFormatException ignored) {
            return 0;
        }
    }

    @Override
    public boolean supports(MethodParameter returnType, Class<? extends HttpMessageConverter<?>> converterType) {
        return true;
    }

    @Override
    public Object beforeBodyWrite(Object body, MethodParameter returnType, MediaType contentType,
            Class<? extends HttpMessageConverter<?>> converterType, ServerHttpRequest request,
            ServerHttpResponse response) {
        String agent = request.getHeaders().getFirst(HttpHeaders.USER_AGENT);
        if (agent == null || !agent.contains("MyScouteeBuild/")) return body;
        var client = CLIENT.matcher(agent);
        if (client.find()) {
            String channel = client.group(2);
            int latest = latest(channel, System.nanoTime());
            if ("iOS".equals(client.group(1)) == "ios".equals(channel) && latest > Long.parseLong(client.group(3))) {
                response.getHeaders().set("X-MyScoutee-Mobile-Build", channel + "/" + latest);
            }
        }
        return body;
    }
}
