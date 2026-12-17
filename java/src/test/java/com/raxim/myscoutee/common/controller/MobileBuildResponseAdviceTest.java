package com.raxim.myscoutee.common.controller;

import java.nio.file.Files;
import java.nio.file.Path;

import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.io.TempDir;
import org.junit.jupiter.api.Tag;
import org.junit.jupiter.api.Test;
import org.springframework.http.HttpHeaders;
import org.springframework.test.web.servlet.MockMvc;
import org.springframework.test.web.servlet.setup.MockMvcBuilders;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.RestController;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.springframework.test.web.servlet.request.MockMvcRequestBuilders.get;
import static org.springframework.test.web.servlet.result.MockMvcResultMatchers.content;
import static org.springframework.test.web.servlet.result.MockMvcResultMatchers.header;

@Tag("standard")
class MobileBuildResponseAdviceTest {
    private static final String HEADER = "X-MyScoutee-Mobile-Build";
    private static final String ANDROID = "Mozilla/5.0 MyScouteeMobile/Android MyScouteeBuild/";
    @TempDir Path directory;
    private MockMvc mvc;
    private Path file;

    @BeforeEach
    void setup() {
        file = directory.resolve("mobile-builds.properties");
        mvc = MockMvcBuilders.standaloneSetup(new ExistingRoutes())
                .setControllerAdvice(new MobileBuildResponseAdvice(10, 4, 6, 0, file)).build();
    }

    @Test
    void partialReleaseIsPickedUpWithoutRestartingOrChangingOtherChannels() throws Exception {
        var advice = new MobileBuildResponseAdvice(1, 4, 6, 0, file);
        long now = System.nanoTime();
        assertEquals(1, advice.latest("apk", now));
        Files.writeString(file, "apk=2\nios=invalid\n");
        assertEquals(2, advice.latest("apk", now + 5_000_000_000L));
        assertEquals(4, advice.latest("play", now + 5_000_000_000L));
        assertEquals(0, advice.latest("ios", now + 5_000_000_000L));
        Files.writeString(file, "apk=0\n");
        assertEquals(0, advice.latest("apk", now + 10_000_000_000L));
        Files.delete(file);
        assertEquals(1, advice.latest("apk", now + 15_000_000_000L));
    }

    @RestController
    static class ExistingRoutes {
        @GetMapping({"/deployment/configuration", "/auth/me"})
        String existingResponse() { return "unchanged"; }
    }

    @Test
    void startupAndSignedInResponsesAdvertiseOnlyTheInstalledDistribution() throws Exception {
        for (String route : new String[]{"/deployment/configuration", "/auth/me"}) {
            for (String value : new String[]{"apk/10", "play/4", "huawei/6"}) {
                mvc.perform(get(route).header(HttpHeaders.USER_AGENT, ANDROID + value.split("/")[0] + "/1"))
                        .andExpect(header().string(HEADER, value))
                        .andExpect(content().string("unchanged"));
            }
        }
        MockMvcBuilders.standaloneSetup(new ExistingRoutes())
                .setControllerAdvice(new MobileBuildResponseAdvice(0, 0, 0, 7, file)).build()
                .perform(get("/auth/me").header(HttpHeaders.USER_AGENT, "MyScouteeMobile/iOS MyScouteeBuild/ios/6"))
                .andExpect(header().string(HEADER, "ios/7"));
    }

    @Test
    void browsersLegacyCurrentNewerMalformedAndUnpublishedClientsStaySilent() throws Exception {
        for (String agent : new String[]{"Mozilla/5.0", "MyScouteeMobile/Android", ANDROID + "play/4",
                ANDROID + "apk/11", ANDROID + "apk/0", ANDROID + "apk/999999999999", ANDROID + "huawei/1x",
                "MyScouteeMobile/iOS MyScouteeBuild/ios/1", "MyScouteeMobile/iOS MyScouteeBuild/apk/1"}) {
            mvc.perform(get("/auth/me").header(HttpHeaders.USER_AGENT, agent))
                    .andExpect(header().doesNotExist(HEADER)).andExpect(content().string("unchanged"));
        }
    }
}
