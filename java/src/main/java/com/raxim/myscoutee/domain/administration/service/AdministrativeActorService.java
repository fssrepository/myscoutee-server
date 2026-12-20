package com.raxim.myscoutee.domain.administration.service;

import java.util.List;
import org.springframework.http.HttpStatus;
import org.springframework.stereotype.Service;
import org.springframework.util.StringUtils;
import org.springframework.web.server.ResponseStatusException;
import com.raxim.myscoutee.common.config.mongo.MongoSessionMode;
import com.raxim.myscoutee.common.config.mongo.MongoSessionModeContext;
import com.raxim.myscoutee.domain.accounts.api.ProfileSummaries;
import com.raxim.myscoutee.domain.accounts.api.ProfileSummary;
import com.raxim.myscoutee.domain.administration.api.AdministrativeActors;
import com.raxim.myscoutee.domain.administration.dto.AdminUserDto;
import com.raxim.myscoutee.domain.platform.api.AdministratorSettings;
import com.raxim.myscoutee.domain.platform.api.AuthenticationMode;

/** Administrator identity and selected base profile, independent of moderation data. */
@Service
public class AdministrativeActorService extends AdministratorProfiles implements AdministrativeActors {
    private static final List<AdminUserDto> DEMO_ADMINS = List.of(
            new AdminUserDto("admin-demo-ava", "Ava Moderation", "AM", "admin1@myscoutee.local",
                    "Moderation workspace", "Reviews reports, feedback, and support chats.", List.of()),
            new AdminUserDto("admin-demo-noel", "Noel Safety", "NS", "admin2@myscoutee.local",
                    "Moderation workspace", "Reviews reports, feedback, and support chats.", List.of()));

    private final AuthenticationMode configProperties;

    public AdministrativeActorService(AuthenticationMode configProperties, ProfileSummaries usersRepository,
            AdministratorSettings appSettingsService) {
        super(usersRepository, appSettingsService);
        this.configProperties = configProperties;
    }

    @Override
    public AdminUserDto resolveAdminActor(String adminUserId) {
        return resolveAdmin(adminUserId);
    }

    private AdminUserDto resolveAdmin(String adminUserId) {
        if (configProperties.isFirebaseEnabled()) {
            AdminUserDto account = resolveFirebaseAdmin();
            return resolveBaseAdminProfile(account, adminUserId);
        }
        if (MongoSessionModeContext.currentMode() != MongoSessionMode.DEMO) {
            throw new ResponseStatusException(HttpStatus.FORBIDDEN, "Admin demo access is restricted to demo data.");
        }
        String normalized = normalize(adminUserId);
        ProfileSummary requested = usersRepository.findByUserId(normalized).orElse(null);
        String accountId = requested != null && requested.getAccountUserId() != null ? requested.getAccountUserId() : normalized;
        AdminUserDto admin = DEMO_ADMINS.stream()
                .filter(candidate -> candidate.id().equals(accountId))
                .findFirst()
                .orElse(DEMO_ADMINS.get(0));
        return resolveBaseAdminProfile(withStoredAdminProfile(admin), adminUserId);
    }

    private AdminUserDto resolveBaseAdminProfile(AdminUserDto account, String requestedId) {
        if (!StringUtils.hasText(requestedId) || account.id().equals(requestedId)) return account;
        ProfileSummary profile = usersRepository.findByUserId(requestedId).orElseThrow(() -> new ResponseStatusException(HttpStatus.FORBIDDEN));
        if (!account.id().equals(profile.getAccountUserId())
            || !com.raxim.myscoutee.domain.groups.api.BaseGroups.isBaseId(profile.getWorkspaceGroupId())
            || !"Admin".equalsIgnoreCase(profile.getHostTier())) throw new ResponseStatusException(HttpStatus.FORBIDDEN);
        return withStoredAdminProfile(new AdminUserDto(profile.getUserId(), account.name(), account.initials(), account.email(), account.headline(), account.about(), account.images()));
    }

    public String baseGroupId(String adminUserId) {
        var actor = resolveAdmin(adminUserId);
        return usersRepository.findByUserId(actor.id()).map(ProfileSummary::getWorkspaceGroupId).orElse(null);
    }

}
