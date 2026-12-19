package com.raxim.myscoutee.domain.integrations.service;

import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.data.mongodb.core.query.Criteria;
import org.springframework.data.mongodb.core.query.Query;
import org.springframework.stereotype.Service;

@Service
public class IntegrationPrivacyService extends ParticipantPrivacy {
    public IntegrationPrivacyService(MongoTemplate mongo) {
        super(mongo);
    }

    @Override protected void removeParticipantInvites(String userId) {
        remove("integrationParticipantInvites", userId, "ownerUserId", "claimedUserId");
    }

    @Override protected void removeExternalIds(String userId) {
        remove("integrationExternalIds", userId, "ownerUserId");
        mongo.remove(Query.query(Criteria.where("resourceType").is("participant")
                .and("internalId").is(userId)), "integrationExternalIds");
    }
}
