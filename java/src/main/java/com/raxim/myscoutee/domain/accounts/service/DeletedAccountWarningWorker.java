package com.raxim.myscoutee.domain.accounts.service;

import com.raxim.myscoutee.domain.email.api.EmailRendering;

import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.stereotype.Service;
import com.raxim.myscoutee.common.config.mongo.ScheduledMongoSessionRunner;
import com.raxim.myscoutee.domain.accounts.document.Users;
import com.raxim.myscoutee.domain.localization.api.TranslationBundles;
import com.raxim.myscoutee.domain.platform.api.SchedulingPolicy;
import com.raxim.myscoutee.domain.notifications.api.NotificationJobs;
import com.raxim.myscoutee.domain.email.api.EmailSending;

@Service
public class DeletedAccountWarningWorker extends DeletedAccountWarning<Users> {
    public DeletedAccountWarningWorker(MongoTemplate mongo, SchedulingPolicy parameters,
            EmailSending email, NotificationJobs jobs, ScheduledMongoSessionRunner databases,
            TranslationBundles i18n, EmailRendering templates,
            com.raxim.myscoutee.domain.accounts.service.AccountJobQueries jobGroupScope) {
        super(Users.class, mongo, parameters::accountPurgeWindowDays, email, jobs, databases, i18n, templates, jobGroupScope);
    }
}
