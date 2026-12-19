package com.raxim.myscoutee.domain.notifications.config;

import java.util.List;
import org.springframework.beans.factory.annotation.Qualifier;
import org.springframework.data.mongodb.MongoDatabaseFactory;
import org.springframework.stereotype.Component;
import jakarta.annotation.PostConstruct;

/** Owns the existing group-scoped notification indexes; names and migration order are unchanged. */
@Component
public class NotificationIndexInitializer {
    private final List<MongoDatabaseFactory> databases;

    public NotificationIndexInitializer(@Qualifier("realMongoDatabaseFactory") MongoDatabaseFactory real,
            @Qualifier("demoMongoDatabaseFactory") MongoDatabaseFactory demo) {
        databases = List.of(real, demo);
    }

    @PostConstruct
    public void initialize() {
        for (var factory : databases) {
            var database = factory.getMongoDatabase();
            NotificationIndexes.grouped(database, "notificationTemplates", "templateKey",
                    "notification_template_key_group", "notification_template_key");
            NotificationIndexes.rules(database);
        }
    }
}
