package com.raxim.myscoutee.domain.affinity.service;
import java.util.List;
import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.data.mongodb.core.query.*;
import com.raxim.myscoutee.domain.affinity.document.UserRate;
import com.raxim.myscoutee.domain.affinity.api.AffinityPrivacy;
@org.springframework.stereotype.Service
public class AffinityPrivacyService implements AffinityPrivacy {
    private final MongoTemplate mongoTemplate;
    public AffinityPrivacyService(MongoTemplate mongo) { mongoTemplate = mongo; }
    public void purgeRatings(String userId) {
        var fields = List.of("ownerUserId", "relatedUserId", "secondaryRelatedUserId", "bridgeUserId", "createdUser", "updatedUser");
        var query = Query.query(Criteria.where("mode").is("pair").orOperator(
                fields.stream().map(field -> Criteria.where(field).is(userId)).toList()));
        query.fields().include("relatedUserId").include("secondaryRelatedUserId");
        var affected = new java.util.HashSet<String>();
        for (var pair : mongoTemplate.find(query, UserRate.class)) {
            if (userId.equals(pair.getRelatedUserId()) || userId.equals(pair.getSecondaryRelatedUserId())) continue;
            affected.add(pair.getRelatedUserId());
            affected.add(pair.getSecondaryRelatedUserId());
        }
        deleteDocumentsByAnyField("userRates", fields, userId);
        if (!affected.isEmpty()) {
            PairRatingProjectionService.rebuild(mongoTemplate, Criteria.where("relatedUserId").in(affected).orOperator(
                    Criteria.where("mode").is("single").and("ownerUserId").in(affected),
                    Criteria.where("mode").is("pair").and("secondaryRelatedUserId").in(affected)));
        }
    }
    public void purgeEdges(String userId) {
        deleteDocumentsByAnyField("userAffinityEdges", List.of("leftUserId", "rightUserId"), userId);
    }
    public void purgeTasks(String userId) {
        deleteDocumentsByAnyField("affinityRecomputeTasks", List.of("targetId", "createdUser", "updatedUser"), userId);
        deleteDocumentsByAnyField("affinityRecomputeTasks", List.of("targetId"), "USER:" + userId);
    }
    public void anonymizeAuthors(String userId) {
        anonymizeUserFieldsByAnyField("affinityConfigs", List.of("changedUser"), userId);
    }
    private void deleteDocumentsByAnyField(String collectionName, List<String> fields, String userId) {
        com.raxim.myscoutee.common.config.mongo.MongoPrivacyOperations.deleteDocumentsByAnyField(mongoTemplate, collectionName, fields, userId);
    }

    private void anonymizeUserFieldsByAnyField(String collectionName, List<String> fields, String userId) {
        com.raxim.myscoutee.common.config.mongo.MongoPrivacyOperations.anonymizeUserFieldsByAnyField(mongoTemplate, collectionName, fields, userId);
    }

}
