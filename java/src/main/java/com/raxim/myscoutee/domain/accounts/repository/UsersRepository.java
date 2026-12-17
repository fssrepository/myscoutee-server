package com.raxim.myscoutee.domain.accounts.repository;

import java.util.Collection;
import java.util.List;
import java.util.Optional;

import org.springframework.data.mongodb.repository.MongoRepository;
import org.springframework.data.mongodb.repository.Query;

import com.raxim.myscoutee.domain.accounts.document.Users;

public interface UsersRepository extends MongoRepository<Users, String> {
    @Query("{ 'userId': ?0, '$or': [ { 'integrationAccess.revision': ?1 }, { 'integrationAccess': null, '$expr': { '$eq': [?1, 0] } } ] }")
    @org.springframework.data.mongodb.repository.Update("{ '$set': { 'integrationAccess': ?2 } }")
    long updateIntegrationAccess(String userId, long expectedRevision,
            com.raxim.myscoutee.domain.integrations.dto.IntegrationAccess value);

    @Query("{ 'userId': ?0, 'workspaceGroupId': null }")
    @org.springframework.data.mongodb.repository.Update("{ '$set': { 'activeWorkspaceGroupId': ?1 } }")
    long updateActiveWorkspace(String accountId, String groupId);

    @Query("{ 'userId': ?0, 'activeWorkspaceGroupId': ?1 }")
    @org.springframework.data.mongodb.repository.Update("{ '$unset': { 'activeWorkspaceGroupId': '' } }")
    long clearActiveWorkspace(String accountId, String groupId);

    @Query("{ 'userId': ?0 }")
    @org.springframework.data.mongodb.repository.Update("{ '$set': { 'locationCoordinates': ?1, 'partitionKey': ?2 } }")
    long updateLocation(String userId, Users.LocationCoordinatesRecord coordinates, String partitionKey);

    Optional<Users> findByWorkspaceGroupIdAndAccountUserId(String workspaceGroupId, String accountUserId);
    List<Users> findByAccountUserId(String accountUserId);
    List<Users> findByWorkspaceGroupId(String workspaceGroupId);
    @Query("{ 'workspaceGroupId': ?0, 'userId': {'$ne': ?1}, 'profileStatus': {'$nin': ['deleted','blocked','inactive']} }")
    org.springframework.data.domain.Page<Users> findPaymentMembers(String workspaceGroupId,String currentUserId,org.springframework.data.domain.Pageable pageable);
    List<Users> findByWorkspaceGroupIdAndAccountUserIdIn(String workspaceGroupId, java.util.Collection<String> accountIds);

    @Query(value = "{}", sort = "{ 'name': 1, 'userId': 1 }", collation = "{ 'locale': 'en', 'strength': 2 }")
    List<Users> findAllByOrderByNameAscUserIdAsc();

    @Query(value = "{}", fields = "{ 'userId': 1, 'workspaceGroupId': 1, 'accountUserId': 1, 'name': 1, 'age': 1, "
            + "'city': 1, 'initials': 1, 'images': 1, 'gender': 1, 'statusText': 1, 'completion': 1, 'profileFormVersion': 1, "
            + "'status': 1, 'profileStatus': 1, 'deletedAtIso': 1, 'hostTier': 1, 'operator': 1, 'locationCoordinates': 1 }",
            sort = "{ 'name': 1, 'userId': 1 }", collation = "{ 'locale': 'en', 'strength': 2 }")
    List<Users> findDemoSelectorProfiles();

    @Query("{ 'userId': ?0 }")
    @org.springframework.data.mongodb.repository.Update("{ '$set': { 'interfaceMode': ?1 } }")
    long updateInterfaceMode(String userId, String interfaceMode);

    Optional<Users> findByUserId(String userId);

    Optional<Users> findFirstByEmail(String email);

    Optional<Users> findFirstByFirebaseUid(String firebaseUid);

    Optional<Users> findFirstByGoogleId(String googleId);

    Optional<Users> findFirstByFacebookId(String facebookId);

    List<Users> findByUserIdIn(Collection<String> userIds);

    List<Users> findByEmailIn(Collection<String> emails);

    List<Users> findByProfileStatus(String profileStatus);

    List<Users> findByProfileStatusIn(Collection<String> profileStatuses);

    List<Users> findByHostTier(String hostTier);

    List<Users> findByPartitionKey(String partitionKey);

    List<Users> findByProfileStatusAndDeletedAtIsoLessThanEqual(String profileStatus, String deletedAtIso);
}
