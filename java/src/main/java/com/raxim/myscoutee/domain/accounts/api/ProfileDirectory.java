package com.raxim.myscoutee.domain.accounts.api;

import java.util.Collection;
import java.util.List;

public interface ProfileDirectory extends JobProfiles, WorkspaceProfile.Lookup {
    java.util.Optional<? extends WorkspaceProfile> findByWorkspaceGroupIdAndAccountUserId(String group, String account);
    List<? extends WorkspaceProfile> findByProfileStatus(String status);
    List<? extends WorkspaceProfile> findByWorkspaceGroupIdAndAccountUserIdIn(String groupId, Collection<String> accounts);
    List<? extends WorkspaceProfile> findAll();
    List<? extends WorkspaceProfile> findByUserIdIn(Collection<String> userIds);
    List<? extends WorkspaceProfile> findByEmailIn(Collection<String> emails);
    List<? extends WorkspaceProfile> findByAccountUserId(String accountId);
    WorkspaceProfile findFirstByUserId(String id);
    boolean existsNotDeleted(String id);
    List<? extends WorkspaceProfile> findNotDeletedByUserIdIn(Collection<String> ids);
    List<String> userIdsByWorkspace(String groupId);
    long countByUserIdIn(Collection<String> ids);
    List<? extends WorkspaceProfile> pageByUserIdIn(Collection<String> ids, int offset, int limit);
    java.util.Set<String> savedContactIds(String userId);
    List<? extends WorkspaceProfile> findAllById(Iterable<String> ids);
    record PaymentMembers(List<? extends WorkspaceProfile> items, long total) {}
    PaymentMembers paymentMembers(String workspace, String actor, int page, int size);
}
