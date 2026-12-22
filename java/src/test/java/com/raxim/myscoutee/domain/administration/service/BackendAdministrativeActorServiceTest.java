package com.raxim.myscoutee.domain.administration.service;

import static org.assertj.core.api.Assertions.assertThat;
import static org.mockito.Mockito.*;

import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Tag;
import org.junit.jupiter.api.Test;
import org.springframework.context.annotation.AnnotationConfigApplicationContext;
import org.springframework.security.core.context.SecurityContextHolder;
import com.raxim.myscoutee.common.config.mongo.MongoSessionMode;
import com.raxim.myscoutee.common.config.mongo.MongoSessionModeContext;
import com.raxim.myscoutee.domain.accounts.api.ProfileSummaries;
import com.raxim.myscoutee.domain.accounts.api.ProfileSummary;
import com.raxim.myscoutee.domain.administration.api.AdministrativeActors;
import com.raxim.myscoutee.domain.platform.api.AdministratorSettings;
import com.raxim.myscoutee.domain.platform.api.AuthenticationMode;

@Tag("standard")
class BackendAdministrativeActorServiceTest {
    private final AuthenticationMode mode = mock(AuthenticationMode.class);
    private final ProfileSummaries profiles = mock(ProfileSummaries.class);
    private final AdministratorSettings settings = mock(AdministratorSettings.class);
    private final AdministrativeActorService service = new AdministrativeActorService(mode, profiles, settings);

    @BeforeEach
    void demoDatabase() { MongoSessionModeContext.set(MongoSessionMode.DEMO); }

    @AfterEach
    void clearContext() {
        MongoSessionModeContext.clear();
        SecurityContextHolder.clearContext();
    }

    @Test
    void startsWithoutModerationOrCommunityBeansAndPreservesStoredAdminProfile() {
        var ava = mock(ProfileSummary.class);
        when(ava.getName()).thenReturn("Stored admin");
        when(ava.getImages()).thenReturn(List.of("avatar.png"));
        doReturn(Optional.of(ava)).when(profiles).findByUserId("admin-demo-ava");
        try (var context = new AnnotationConfigApplicationContext()) {
            context.registerBean(AuthenticationMode.class, () -> mode);
            context.registerBean(ProfileSummaries.class, () -> profiles);
            context.registerBean(AdministratorSettings.class, () -> settings);
            context.register(AdministrativeActorService.class);
            context.refresh();
            var actor = context.getBean(AdministrativeActors.class).resolveAdminActor("admin-demo-ava");
            assertThat(actor.id()).isEqualTo("admin-demo-ava");
            assertThat(actor.name()).isEqualTo("Stored admin");
            assertThat(actor.images()).containsExactly("avatar.png");
            verify(profiles, times(2)).findByUserId("admin-demo-ava");
            verifyNoMoreInteractions(profiles);
        }
    }

    @Test
    void acceptedBaseAdminKeepsItsExistingScope() {
        var workspace = mock(ProfileSummary.class);
        when(workspace.getUserId()).thenReturn("ava-work");
        when(workspace.getAccountUserId()).thenReturn("admin-demo-ava");
        when(workspace.getWorkspaceGroupId()).thenReturn("myscoutee-work");
        when(workspace.getHostTier()).thenReturn("Admin");
        doReturn(Optional.of(workspace)).when(profiles).findByUserId("ava-work");
        assertThat(service.baseGroupId("ava-work")).isEqualTo("myscoutee-work");
        verify(profiles, times(4)).findByUserId("ava-work");
        verify(profiles).findByUserId("admin-demo-ava");
        verifyNoMoreInteractions(profiles);
    }
}
