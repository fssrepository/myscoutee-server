package com.raxim.myscoutee.domain.accounts.service;

import java.util.Optional;
import org.springframework.cache.annotation.CacheEvict;
import org.springframework.context.annotation.Lazy;
import org.springframework.http.HttpStatus;
import org.springframework.context.MessageSource;
import org.springframework.stereotype.Service;
import org.springframework.util.StringUtils;
import org.springframework.web.server.ResponseStatusException;
import com.raxim.myscoutee.domain.accounts.api.ProfileReadState;
import com.raxim.myscoutee.domain.accounts.api.SelectedProfile;
import com.raxim.myscoutee.domain.accounts.document.Users;
import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.*;
import com.raxim.myscoutee.domain.accounts.dto.AccountLifecycleDtos.UserSubmitActionResponseDto;
import com.raxim.myscoutee.domain.accounts.repository.UsersRepository;
import com.raxim.myscoutee.domain.accounts.repository.UserSessionActionsRepository;
import com.raxim.myscoutee.domain.access.api.AccessPermissions;
import com.raxim.myscoutee.domain.administration.api.OperationalTelemetry;
import com.raxim.myscoutee.domain.notifications.api.NotificationJobs;
import com.raxim.myscoutee.domain.platform.api.JobAudience;
import com.raxim.myscoutee.domain.platform.api.JobGroupContext;

/** Existing logout audit and account-deletion initiation, without profile discovery. */
@Service
public class AccountLifecycleService implements com.raxim.myscoutee.domain.accounts.api.AccountDeletion {
    private final AccountMessages messages;
    private final UsersRepository usersRepository;
    private final UserSessionActionsRepository userSessionActionsRepository;
    private final SelectedProfile selectedProfile;
    private final ProfileStatusWork profileStatusWork;
    private final AccessPermissions accessControlService;
    private final OperationalTelemetry adminTelemetryService;
    private final ProfileReadState readState;
    private final JobAudience jobGroupScope;
    private final NotificationJobs notificationRuleRegistryService;

    public AccountLifecycleService(UsersRepository usersRepository, UserSessionActionsRepository userSessionActionsRepository,
            SelectedProfile selectedProfile, ProfileStatusWork profileStatusWork, AccessPermissions accessControlService,
            OperationalTelemetry adminTelemetryService, @Lazy ProfileReadState readState, JobAudience jobGroupScope,
            Optional<NotificationJobs> notificationRuleRegistryService, MessageSource messageSource) {
        this.messages = new AccountMessages(messageSource);
        this.usersRepository = usersRepository; this.userSessionActionsRepository = userSessionActionsRepository;
        this.selectedProfile = selectedProfile; this.profileStatusWork = profileStatusWork;
        this.accessControlService = accessControlService; this.adminTelemetryService = adminTelemetryService;
        this.readState = readState; this.jobGroupScope = jobGroupScope;
        this.notificationRuleRegistryService = notificationRuleRegistryService.orElse(null);
    }

    public UserSubmitActionResponseDto logout(UserLogoutRequestDto request) {
        String resolvedUserId = selectedProfile.resolveSelectedUserId(request == null ? null : request.userId());
        if (!StringUtils.hasText(resolvedUserId)) {
            return new UserSubmitActionResponseDto(false, messages.logoutError());
        }
        AccountLifecycle.recordSessionAction(userSessionActionsRepository, resolvedUserId, "logout", "session");
        return new UserSubmitActionResponseDto(true, null);
    }

    @CacheEvict(value = "demo_users", allEntries = true)
    public UserSubmitActionResponseDto deleteUser(UserDeleteRequestDto request) {
        String resolvedUserId = selectedProfile.resolveSelectedUserId(request == null ? null : request.userId());
        if (!StringUtils.hasText(resolvedUserId)) {
            return new UserSubmitActionResponseDto(false, messages.deleteError());
        }
        if (!accessControlService.canCurrentActorDeleteProfile(resolvedUserId)) {
            throw new ResponseStatusException(HttpStatus.FORBIDDEN, "Authenticated user is not allowed to delete this profile.");
        }
        return scheduleUserDeletionByUserId(resolvedUserId, "status:D");
    }

    @CacheEvict(value = "demo_users", allEntries = true)
    @Override
    public UserSubmitActionResponseDto scheduleUserDeletionByUserId(String userId, String source) {
        String resolvedUserId = normalizeId(userId);
        if (!StringUtils.hasText(resolvedUserId)) {
            return new UserSubmitActionResponseDto(false, messages.deleteError());
        }

        Users user = usersRepository.findByUserId(resolvedUserId)
                .or(() -> usersRepository.findById(resolvedUserId))
                .orElse(null);
        if (user == null) {
            return new UserSubmitActionResponseDto(false, messages.deleteError());
        }

        boolean newlyTrackedForPurge = AccountLifecycle.markForDeletion(user);
        profileStatusWork.save(user);
        if (newlyTrackedForPurge) {
            adjustAccountPurgePendingCount(user.getUserId(), 1);
        }
        readState.evictUserReadCaches(resolvedUserId);
        AccountLifecycle.recordSessionAction(userSessionActionsRepository, resolvedUserId, "delete", StringUtils.hasText(source) ? source : "status:D");
        adminTelemetryService.record("profile.deleted", "profiles", resolvedUserId, resolvedUserId);
        return new UserSubmitActionResponseDto(true, null);
    }

    void adjustAccountPurgePendingCount(String userId, int delta) {
        if (delta == 0 || notificationRuleRegistryService == null) {
            return;
        }
        JobGroupContext.run(jobGroupScope.forUser(userId), () -> notificationRuleRegistryService.adjustPendingCount(
                NotificationJobs.RULE_ACCOUNT_PURGE, delta, "admin.jobs.table.affected"));
    }

    private String normalizeId(String value) { return value == null ? "" : value.trim(); }
}
