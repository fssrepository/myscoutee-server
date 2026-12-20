package com.raxim.myscoutee.domain.accounts.service;

import java.util.Objects;
import org.springframework.context.annotation.Lazy;
import org.springframework.http.HttpStatus;
import org.springframework.context.MessageSource;
import org.springframework.stereotype.Service;
import org.springframework.util.StringUtils;
import org.springframework.web.server.ResponseStatusException;
import com.raxim.myscoutee.common.dto.LocationCoordinatesDto;
import com.raxim.myscoutee.domain.accounts.api.LocationEligibility;
import com.raxim.myscoutee.domain.accounts.api.ProfileReadState;
import com.raxim.myscoutee.domain.accounts.document.Users;
import com.raxim.myscoutee.domain.accounts.repository.UsersRepository;
import com.raxim.myscoutee.domain.access.api.AccessPermissions;
import com.raxim.myscoutee.domain.access.api.RegionSecurity;
import com.raxim.myscoutee.domain.platform.api.CountryDirectory;

/** Account location writes and login-region policy, independent of profile discovery. */
@Service
public class AccountLocationService extends AccountRegion<Users> implements LocationEligibility {
    private static final String DEFAULT_SEED_PARTITION_KEY = "country:hu";
    private static final String SEED_USER_IMAGE_HOST = "randomuser.me/";
    private final UsersRepository usersRepository;
    private final SelectedProfileService<Users> selectedProfile;
    private final AccessPermissions accessControlService;
    private final ProfileReadState readState;

    public AccountLocationService(UsersRepository usersRepository, SelectedProfileService<Users> selectedProfile,
            AccessPermissions accessControlService, CountryDirectory countryPartitionService,
            RegionSecurity regionSecurityProperties, @Lazy ProfileReadState readState, MessageSource messageSource) {
        super(countryPartitionService, regionSecurityProperties, messageSource);
        this.usersRepository = usersRepository; this.selectedProfile = selectedProfile;
        this.accessControlService = accessControlService;
        this.readState = readState;
    }

    // The profile-load caller retains its demo-selector eviction after producing the response.
    public void updateLoadedLocation(String requestedUserId, Double latitude, Double longitude) {
        if (latitude != null || longitude != null) {
            if (latitude == null || longitude == null || !Double.isFinite(latitude) || !Double.isFinite(longitude)
                    || Math.abs(latitude) > 90 || Math.abs(longitude) > 180) {
                throw new ResponseStatusException(HttpStatus.BAD_REQUEST, "Invalid location coordinates.");
            }
            Users selected = selectedProfile.resolveCurrentUser(requestedUserId);
            if (selected == null) throw new ResponseStatusException(HttpStatus.NOT_FOUND, "Profile not found.");
            if (!accessControlService.canCurrentActorEditProfile(selected.getUserId())) {
                throw new ResponseStatusException(HttpStatus.FORBIDDEN, "Authenticated user is not allowed to edit this profile.");
            }
            var coordinates = new LocationCoordinatesDto(latitude, longitude);
            Users account = StringUtils.hasText(selected.getAccountUserId())
                    ? usersRepository.findByUserId(selected.getAccountUserId()).orElseThrow(
                            () -> new ResponseStatusException(HttpStatus.NOT_FOUND, "Account not found.")) : selected;
            String resolvedPartition = countryPartitionService.resolvePartitionKey(coordinates, account.getPartitionKey());
            if (regionSecurityProperties.isEnabled() && !StringUtils.hasText(resolvedPartition)) {
                // Discard an unsupported pending sample, not the already admitted profile load.
                if (account.getLocationCoordinates() != null) return;
                throw new ResponseStatusException(HttpStatus.FORBIDDEN, messages.regionUnavailable());
            }
            // Resolve the point once for the account and group profile, before either field update.
            String accountPartition = resolveStoredPartitionKey(resolvedPartition, account.getPartitionKey(), account);
            String selectedPartition = account == selected ? accountPartition
                    : resolveStoredPartitionKey(resolvedPartition, selected.getPartitionKey(), selected);
            persistLoadedLocation(account, coordinates, accountPartition);
            if (account != selected) persistLoadedLocation(selected, coordinates, selectedPartition);
        }
    }

    private void persistLoadedLocation(Users user, LocationCoordinatesDto coordinates, String partition) {
        var record = toLocationCoordinatesRecord(coordinates);
        usersRepository.updateLocation(user.getUserId(), record, partition);
        user.setLocationCoordinates(record);
        user.setPartitionKey(partition);
        readState.evictUserReadCaches(user.getUserId());
    }

    java.util.Map<LocationCoordinatesDto, Boolean> demoLocationRequirements(java.util.List<LocationCoordinatesDto> coordinates) {
        var points = coordinates.stream().filter(point -> point != null
                && point.latitude() != null && point.longitude() != null
                && Double.isFinite(point.latitude()) && Double.isFinite(point.longitude())
                && Math.abs(point.latitude()) <= 90 && Math.abs(point.longitude()) <= 180).distinct().toList();
        var required = new java.util.HashMap<LocationCoordinatesDto, Boolean>();
        if (!regionSecurityProperties.isEnabled()) {
            points.forEach(point -> required.put(point, false));
            return required;
        }
        for (int start = 0; start < points.size(); start += CountryDirectory.MAX_PARTITION_BATCH_SIZE) {
            var batch = points.subList(start, Math.min(points.size(), start + CountryDirectory.MAX_PARTITION_BATCH_SIZE));
            var partitions = countryPartitionService.resolvePartitionKeys(batch);
            if (partitions == null || partitions.size() != batch.size()) {
                throw new IllegalStateException("Incomplete country partition batch response.");
            }
            for (int index = 0; index < batch.size(); index++) {
                required.put(batch.get(index), !StringUtils.hasText(partitions.get(index)));
            }
        }
        return required;
    }

    String resolveStoredPartitionKey(
            LocationCoordinatesDto coordinates,
            String currentPartitionKey,
            Users partitionOwner) {
        String resolvedPartitionKey = countryPartitionService.resolvePartitionKey(coordinates);
        return resolveStoredPartitionKey(resolvedPartitionKey, currentPartitionKey, partitionOwner);
    }

    @Override
    String resolveStoredPartitionKey(String resolvedPartitionKey, String currentPartitionKey, Users partitionOwner) {
        String resolved = super.resolveStoredPartitionKey(resolvedPartitionKey, currentPartitionKey, partitionOwner);
        if (resolved != null) return resolved;
        return isSeedLikeHungaryUser(partitionOwner) ? DEFAULT_SEED_PARTITION_KEY : null;
    }

    private boolean isSeedLikeHungaryUser(Users user) {
        if (user == null) {
            return false;
        }

        return (user.getImages() == null ? java.util.stream.Stream.<String>empty() : user.getImages().stream())
                .filter(Objects::nonNull).map(String::trim).filter(StringUtils::hasText)
                .anyMatch(this::isSeedImageUrl);
    }

    private boolean isSeedImageUrl(String value) {
        return safeText(value).contains(SEED_USER_IMAGE_HOST);
    }

    static LocationCoordinatesDto toLocationCoordinatesDto(Users.LocationCoordinatesRecord record) {
        if (record == null) {
            return null;
        }
        return new LocationCoordinatesDto(record.latitude(), record.longitude());
    }

    static Users.LocationCoordinatesRecord toLocationCoordinatesRecord(LocationCoordinatesDto dto) {
        if (dto == null) {
            return null;
        }
        return new Users.LocationCoordinatesRecord(dto.latitude(), dto.longitude());
    }

    private String safeText(String value) { return value == null ? "" : value.trim(); }
}
