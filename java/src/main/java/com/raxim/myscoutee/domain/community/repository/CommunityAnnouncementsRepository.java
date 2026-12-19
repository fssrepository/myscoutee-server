package com.raxim.myscoutee.domain.community.repository;

import java.util.List;
import org.springframework.data.domain.Pageable;
import org.springframework.data.mongodb.repository.MongoRepository;
import com.raxim.myscoutee.domain.community.document.CommunityAnnouncement;

public interface CommunityAnnouncementsRepository extends MongoRepository<CommunityAnnouncement, String> {
    @org.springframework.data.mongodb.repository.Meta(cursorBatchSize = 50)
    java.util.stream.Stream<CommunityAnnouncement> streamByCommunityIdOrderByIdAsc(String communityId);
    List<CommunityAnnouncement> findByCommunityIdAndStatus(String communityId, String status, Pageable page);
    List<CommunityAnnouncement> findByCommunityIdAndStatusAndVoting(String communityId, String status, boolean voting, Pageable page);
    @org.springframework.data.mongodb.repository.Meta(cursorBatchSize = 100)
    @org.springframework.data.mongodb.repository.Query(value = "{'status':'published','voting':true,'$or':[{'deadlineIso':{'$lte':?0}},{'closedAtIso':{'$ne':null}}],'closureNotifiedAtIso':null}",
            sort = "{'_id':1}")
    java.util.stream.Stream<CommunityAnnouncement> pendingClosure(String now);
    @org.springframework.data.mongodb.repository.Aggregation(pipeline = {
        "{'$match':{'status':'published','voting':true,'closureNotifiedAtIso':null}}",
        "{'$project':{'_id':0,'due':{'$cond':[{'$ne':[{'$ifNull':['$closedAtIso',null]},null]},'1970-01-01T00:00:00Z','$deadlineIso']}}}",
        "{'$sort':{'due':1}}", "{'$limit':1}"
    })
    java.util.Optional<ClosureDeadline> nextClosure();
    record ClosureDeadline(String due) {}
}
