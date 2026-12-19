package com.raxim.myscoutee.domain.help.repository;

import java.util.List;
import java.util.Optional;

import org.springframework.data.mongodb.repository.MongoRepository;

import com.raxim.myscoutee.domain.help.document.HelpCenterRevision;

public interface HelpCenterRevisionsRepository extends MongoRepository<HelpCenterRevision, String> {
    Optional<HelpCenterRevision> findFirstByBaseGroupIdAndDocumentTypeAndLangAndContextKeyAndActiveTrueOrderByVersionDesc(
            String baseGroupId, String documentType, String lang, String contextKey);

    Optional<HelpCenterRevision> findFirstByBaseGroupIdAndDocumentTypeAndLangAndActiveTrueOrderByVersionDesc(
            String baseGroupId, String documentType, String lang);

    boolean existsByDocumentTypeAndContextKeyAndIsSystemTrue(String documentType, String contextKey);

    Optional<HelpCenterRevision> findFirstByActiveTrueOrderByVersionDesc();

    List<HelpCenterRevision> findAllByOrderByVersionDesc();

    // Exclude only canonical values known to belong to another document or language.
    // Missing and legacy values still pass through the existing Java normalizer.
    @org.springframework.data.mongodb.repository.Query(value = "{ 'baseGroupId': ?0, 'active': true, "
            + "'documentType': { '$nin': ?1 }, 'lang': { '$nin': ?2 } }", sort = "{ 'version': -1 }")
    List<HelpCenterRevision> findActiveCandidates(String baseGroupId, List<String> otherKinds, List<String> otherLanguages);

    List<HelpCenterRevision> findByBaseGroupIdOrderByVersionDesc(String baseGroupId);

    Optional<HelpCenterRevision> findFirstByDocumentTypeAndLangAndActiveTrueOrderByVersionDesc(String documentType, String lang);

    Optional<HelpCenterRevision> findFirstByOrderByVersionDesc();
}
