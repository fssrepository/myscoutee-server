package com.raxim.myscoutee.domain.accounts.controller;

import org.springframework.http.HttpStatus;
import org.springframework.web.server.ResponseStatusException;
import org.springframework.web.bind.annotation.PostMapping;
import org.springframework.web.bind.annotation.RequestBody;
import org.springframework.web.bind.annotation.RequestMapping;
import org.springframework.web.bind.annotation.RestController;

import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.UserByIdResponseDto;
import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.DemoUserListItemDto;
import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.ProfileExtDto;
import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.ProfileExtByIdResponseDto;
import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.UserDto;
import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.UserFilterPreferencesRequestDto;
import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.UserRealtimeLongPollRequestDto;
import com.raxim.myscoutee.domain.accounts.dto.AuthDtos.UserRealtimeLongPollResponseDto;
import com.raxim.myscoutee.domain.accounts.service.HomeUserProfileService;
import com.raxim.myscoutee.domain.groups.api.ProfileWorkspaceLoads;
import com.raxim.myscoutee.domain.groups.api.WorkspaceContext;
import jakarta.servlet.http.HttpServletResponse;
import com.raxim.myscoutee.domain.accounts.service.UserLoginSessionService;

@RestController
@RequestMapping("/auth")
public class AuthController extends AuthEndpoints<
        DemoUserListItemDto, UserByIdResponseDto, UserDto, ProfileExtDto, ProfileExtByIdResponseDto> {
    private final HomeUserProfileService homeUserProfileService;
    private final ProfileWorkspaceLoads groups;

    public AuthController(
            HomeUserProfileService homeUserProfileService,
            UserLoginSessionService userLoginSessionService,
            ProfileWorkspaceLoads groups,
            com.raxim.myscoutee.domain.accounts.service.AccountLoginService accountLoginService) {
        super(homeUserProfileService, userLoginSessionService, accountLoginService);
        this.groups = groups;
        this.homeUserProfileService = homeUserProfileService;
    }

    @PostMapping("/me/realtime/long-poll")
    public UserRealtimeLongPollResponseDto queryRealtimeSnapshot(@RequestBody UserRealtimeLongPollRequestDto request) {
        return homeUserProfileService.queryRealtimeSnapshot(request);
    }

    @PostMapping("/me/filter-preferences")
    public void saveFilterPreferences(@RequestBody UserFilterPreferencesRequestDto request) {
        homeUserProfileService.saveUserFilterPreferences(request.userId(), request.filterPreferences());
    }

    @Override
    public ProfileExtByIdResponseDto loadProfileExt(String userId, String groupId, Double latitude, Double longitude,
            HttpServletResponse httpResponse) {
        var response = super.loadProfileExt(userId, groupId, latitude, longitude, httpResponse);
        if (response == null) return null;
        var actor = homeUserProfileService.resolveCurrentUser(userId);
        if (actor == null) throw new ResponseStatusException(HttpStatus.UNAUTHORIZED);
        String accountId = actor.getAccountUserId() == null ? actor.getUserId() : actor.getAccountUserId();
        var context = groups.loadProfileWorkspace(accountId, WorkspaceContext.currentGroupId(), groupId);
        return new ProfileExtByIdResponseDto(response.profileExt(), response.filterCount(), response.filterPreferences(),
                response.counterOverrides(), context.workspace(), context.accountProfile());
    }
}
