package com.raxim.myscoutee.domain.accounts.security.firebase;

import java.util.List;
import org.springframework.stereotype.Service;

import com.raxim.myscoutee.domain.accounts.document.Users;
import com.raxim.myscoutee.domain.accounts.repository.UsersRepository;
import com.raxim.myscoutee.domain.accounts.security.firebase.dto.FirebasePrincipal;
import com.raxim.myscoutee.domain.platform.api.AdministratorSettings;
import com.raxim.myscoutee.domain.platform.api.RuntimeConfiguration;

@Service
public class FirebaseService extends FirebaseAccounts<Users> {
    public FirebaseService(
            RuntimeConfiguration config,
            UsersRepository usersRepository,
            AdministratorSettings appSettingsService) {
        super(config, usersRepository, appSettingsService);
    }

    @Override
    protected Users newUserWithEmptyActivities() {
        Users user = new Users();
        user.setActivities(new Users.UserActivitiesRecord(
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                new Users.UserChatCountersRecord(0, 0, 0, 0, 0, 0),
                new Users.UserEventCountersRecord(0, 0, 0, 0, 0, 0, 0),
                new Users.UserAssetCountersRecord(0, 0, 0, 0),
                new Users.UserFeedbackCountersRecord(0, 0, 0, 0),
                0, 0, 0));
        return user;
    }

    @Override
    protected FirebasePrincipal principal(
            String id, String email, List<String> authorities, Users user, boolean emailVerified) {
        return new FirebasePrincipal(id, email, authorities, user, emailVerified);
    }
}
