package com.raxim.myscoutee.domain.accounts.service;

import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.stereotype.Service;

import com.raxim.myscoutee.domain.accounts.document.Users;
import com.raxim.myscoutee.domain.accounts.repository.UsersRepository;

@Service
public class AccountNotificationService extends AccountNotificationDelivery<Users, Users.UserDeviceRecord> {
    public AccountNotificationService(UsersRepository users, MongoTemplate mongo) {
        super(Users.class, users, mongo);
    }
}
