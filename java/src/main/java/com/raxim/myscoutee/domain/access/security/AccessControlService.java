package com.raxim.myscoutee.domain.access.security;

import com.raxim.myscoutee.domain.access.api.ResourcePermissions;
import com.raxim.myscoutee.domain.access.api.AccessPolicyKeys;
import org.springframework.security.core.context.SecurityContextHolder;
import java.util.List;
import org.springframework.stereotype.Service;
import org.springframework.util.StringUtils;
import com.raxim.myscoutee.domain.platform.api.RuntimeConfiguration;
import com.raxim.myscoutee.domain.access.repository.AccessGrantsRepository;
import com.raxim.myscoutee.domain.access.repository.AccessPolicyDefinitionsRepository;

@Service("accessControl")
public class AccessControlService extends AccessRules<ResourcePermissions> implements ResourcePermissions {
    private final MemberPolicyFacts memberPolicyFacts;
    public AccessControlService(
            AccessGrantsRepository accessGrantsRepository,
            AccessPolicyDefinitionsRepository accessPolicyDefinitionsRepository,
            RuntimeConfiguration configProperties,
            List<AccessPolicyCondition<? super ResourcePermissions>> conditions,
            MemberPolicyFacts memberPolicyFacts,
            ChatPolicyFacts chatPolicyFacts) {
        super(ResourcePermissions.class, accessGrantsRepository, accessPolicyDefinitionsRepository,
                configProperties, conditions, chatPolicyFacts);
        this.memberPolicyFacts = memberPolicyFacts;
    }

    @Override public boolean canCurrentActorAssignEventResourceScope(String requestedEventId, String requestedSubEventId, String requestedOwnerId) {
        String eventId = normalizeId(requestedEventId);
        String subEventId = normalizeId(requestedSubEventId);
        String ownerId = normalizeId(requestedOwnerId);
        if (!StringUtils.hasText(eventId) || !StringUtils.hasText(subEventId) || !StringUtils.hasText(ownerId)) return false;
        String actorId = resolveActorUserId(SecurityContextHolder.getContext().getAuthentication());
        return StringUtils.hasText(actorId) && can(AccessPolicyKeys.RESOURCE_ASSIGN_SUBMIT, actorId, ownerId, eventId);
    }

    public boolean canAssignEventResourcesForSubject(String eventId, String userId) {
        String normalizedEventId = normalizeId(eventId);
        String normalizedUserId = normalizeId(userId);
        if (!StringUtils.hasText(normalizedEventId) || !StringUtils.hasText(normalizedUserId)) {
            return false;
        }
        return can(AccessPolicyKeys.RESOURCE_ASSIGN_SUBJECT, null, normalizedUserId, normalizedEventId);
    }

    public boolean canReceiveEventAssetManagerRole(String eventId, String userId) {
        String normalizedEventId = normalizeId(eventId);
        String normalizedUserId = normalizeId(userId);
        if (!StringUtils.hasText(normalizedEventId) || !StringUtils.hasText(normalizedUserId)) {
            return false;
        }
        return can(AccessPolicyKeys.ASSET_MANAGER_PROMOTE_TARGET, null, normalizedUserId, normalizedEventId);
    }

    public boolean canCurrentActorCreateAsset(String ownerUserId, String assetId) {
        return canCurrentActorUseAssetPolicy(AccessPolicyKeys.ASSET_CREATE, ownerUserId, assetId);
    }

    public boolean canCurrentActorReplaceAssets(String ownerUserId) {
        return canCurrentActorUseAssetPolicy(AccessPolicyKeys.ASSET_REPLACE, ownerUserId, ownerUserId);
    }

    public boolean canCurrentActorEditAsset(String ownerUserId, String assetId) {
        return canCurrentActorUseAssetPolicy(AccessPolicyKeys.ASSET_EDIT, ownerUserId, assetId);
    }

    public boolean canCurrentActorDeleteAsset(String ownerUserId, String assetId) {
        return canCurrentActorUseAssetPolicy(AccessPolicyKeys.ASSET_DELETE, ownerUserId, assetId);
    }

    public boolean canCurrentActorRestoreAsset(String ownerUserId, String assetId) {
        return canCurrentActorUseAssetPolicy(AccessPolicyKeys.ASSET_RESTORE, ownerUserId, assetId);
    }

    public boolean canCurrentActorTakeOverAsset(String actorUserId, String assetId) {
        return canCurrentActorUseAssetPolicy(AccessPolicyKeys.ASSET_TAKEOVER, actorUserId, assetId);
    }

    public boolean canCurrentActorPromoteAssetManager(String actorUserId, String assetId) {
        return canCurrentActorUseAssetPolicy(AccessPolicyKeys.ASSET_MANAGER_PROMOTE_ACTOR, actorUserId, assetId);
    }

    public boolean canCurrentActorCreateEvent(String ownerUserId, String eventId) {
        return canCurrentActorUsePolicy(AccessPolicyKeys.EVENT_CREATE, ownerUserId, eventId);
    }

    public boolean canCurrentActorEditEvent(String eventId) {
        return canCurrentActorUseCurrentSubjectPolicy(AccessPolicyKeys.EVENT_EDIT, eventId);
    }

    public boolean canCurrentActorPublishEvent(String eventId) {
        return canCurrentActorUseCurrentSubjectPolicy(AccessPolicyKeys.EVENT_PUBLISH, eventId);
    }

    public boolean canCurrentActorUnpublishEvent(String eventId) {
        return canCurrentActorUseCurrentSubjectPolicy(AccessPolicyKeys.EVENT_UNPUBLISH, eventId);
    }

    public boolean canCurrentActorDeleteEvent(String eventId) {
        return canCurrentActorUseCurrentSubjectPolicy(AccessPolicyKeys.EVENT_DELETE, eventId);
    }

    public boolean canCurrentActorRestoreEvent(String eventId) {
        return canCurrentActorUseCurrentSubjectPolicy(AccessPolicyKeys.EVENT_RESTORE, eventId);
    }

    public boolean canCurrentActorTakeOverEvent(String eventId) {
        return canCurrentActorUseCurrentSubjectPolicy(AccessPolicyKeys.EVENT_TAKEOVER, eventId);
    }

    public boolean canCurrentActorJoinEvent(String userId, String eventId) {
        return canCurrentActorUsePolicy(AccessPolicyKeys.EVENT_JOIN, userId, eventId);
    }

    public boolean canCurrentActorApplyEventStageAction(String eventId) {
        return canCurrentActorUseCurrentSubjectPolicy(AccessPolicyKeys.EVENT_STAGE_ACTION, eventId);
    }

    public boolean canCurrentActorRequestAssetBorrow(String requesterUserId, String eventId) {
        return canCurrentActorUsePolicy(AccessPolicyKeys.ASSET_BORROW_REQUEST, requesterUserId, eventId);
    }

    public boolean canCurrentActorApproveAssetBorrow(String requesterUserId, String assetId) {
        return canCurrentActorUsePolicy(AccessPolicyKeys.ASSET_BORROW_APPROVE, requesterUserId, assetId);
    }

    public boolean canCurrentActorRejectAssetBorrow(String requesterUserId, String assetId) {
        return canCurrentActorUsePolicy(AccessPolicyKeys.ASSET_BORROW_REJECT, requesterUserId, assetId);
    }

    public boolean canCurrentActorCancelAssetBorrow(String requesterUserId, String assetId) {
        return canCurrentActorUsePolicy(AccessPolicyKeys.ASSET_BORROW_CANCEL, requesterUserId, assetId);
    }

    public boolean canCurrentActorSubmitLeaderboardEntry(String actorUserId, String eventId) {
        return canCurrentActorUsePolicy(AccessPolicyKeys.EVENT_LEADERBOARD_ENTRY_SUBMIT, actorUserId, eventId);
    }

    public boolean canCurrentActorSubmitFeedback(String userId, String eventId) {
        return canCurrentActorUsePolicy(AccessPolicyKeys.FEEDBACK_SUBMIT, userId, eventId);
    }

    public boolean canCurrentActorSaveFeedbackNote(String userId, String eventId) {
        return canCurrentActorUsePolicy(AccessPolicyKeys.FEEDBACK_NOTE, userId, eventId);
    }

    public boolean canCurrentActorRemoveFeedback(String userId, String eventId) {
        return canCurrentActorUsePolicy(AccessPolicyKeys.FEEDBACK_REMOVE, userId, eventId);
    }

    public boolean canCurrentActorRestoreFeedback(String userId, String eventId) {
        return canCurrentActorUsePolicy(AccessPolicyKeys.FEEDBACK_RESTORE, userId, eventId);
    }

    private boolean canCurrentActorUseAssetPolicy(String policyKey, String subjectUserId, String resourceId) {
        boolean allowed = requiresAuthenticatedActor()
                ? can(policyKey, memberPolicyFacts.accountUserId(resolveActorUserId(
                        SecurityContextHolder.getContext().getAuthentication())), subjectUserId, resourceId)
                : canCurrentActorUsePolicy(policyKey, subjectUserId, resourceId);
        if (!allowed) {
            return false;
        }
        boolean existingOwnerAction = AccessPolicyKeys.ASSET_EDIT.equals(policyKey)
                || AccessPolicyKeys.ASSET_DELETE.equals(policyKey)
                || AccessPolicyKeys.ASSET_RESTORE.equals(policyKey);
        return !requiresAuthenticatedActor() || !existingOwnerAction
                || memberPolicyFacts.isAssetOwner(resourceId, subjectUserId);
    }

    private boolean canCurrentActorUseCurrentSubjectPolicy(String policyKey, String resourceId) {
        String normalizedResourceId = normalizeId(resourceId);
        if (!StringUtils.hasText(normalizedResourceId)) {
            return false;
        }
        String actorUserId = resolveActorUserId(SecurityContextHolder.getContext().getAuthentication());
        return StringUtils.hasText(actorUserId)
                && can(policyKey, actorUserId, actorUserId, normalizedResourceId);
    }

    public boolean canManageEventMembers(String eventId, String actorUserId) {
        String normalizedEventId = normalizeId(eventId);
        String normalizedActorUserId = normalizeId(actorUserId);
        if (!StringUtils.hasText(normalizedEventId) || !StringUtils.hasText(normalizedActorUserId)) {
            return false;
        }
        return can(AccessPolicyKeys.EVENT_MEMBER_MANAGE, normalizedActorUserId, normalizedActorUserId, normalizedEventId);
    }

    public boolean canCurrentActorViewEventMembers(String eventId) {
        return canCurrentActorUseCurrentSubjectPolicy(AccessPolicyKeys.EVENT_MEMBER_VIEW, eventId);
    }

    public boolean canAcceptEventMember(String eventId, String actorUserId, String targetUserId) {
        return canEventMemberAction(
                AccessPolicyKeys.EVENT_MEMBER_ACCEPT,
                eventId,
                actorUserId,
                targetUserId);
    }

    public boolean canRemoveEventMember(String eventId, String actorUserId, String targetUserId) {
        return canEventMemberAction(
                AccessPolicyKeys.EVENT_MEMBER_REMOVE,
                eventId,
                actorUserId,
                targetUserId);
    }

    public boolean canDisqualifyEventMember(String eventId, String actorUserId, String targetUserId) {
        return canEventMemberAction(
                AccessPolicyKeys.EVENT_MEMBER_DISQUALIFY,
                eventId,
                actorUserId,
                targetUserId);
    }

    public boolean canReinstateEventMember(String eventId, String actorUserId, String targetUserId) {
        return canEventMemberAction(
                AccessPolicyKeys.EVENT_MEMBER_REINSTATE,
                eventId,
                actorUserId,
                targetUserId);
    }

    public boolean canInviteEventMembers(String eventId, String actorUserId) {
        String normalizedEventId = normalizeId(eventId);
        String normalizedActorUserId = normalizeId(actorUserId);
        if (!StringUtils.hasText(normalizedEventId) || !StringUtils.hasText(normalizedActorUserId)) {
            return false;
        }
        return can(AccessPolicyKeys.EVENT_MEMBER_INVITE, normalizedActorUserId, normalizedActorUserId, normalizedEventId);
    }

    public boolean canCurrentActorManageEventResourceScope(String requestedEventId) {
        String eventId = normalizeId(requestedEventId);
        if (!StringUtils.hasText(eventId)) {
            return false;
        }
        String actorUserId = resolveActorUserId(SecurityContextHolder.getContext().getAuthentication());
        return StringUtils.hasText(actorUserId)
                && can(AccessPolicyKeys.RESOURCE_ASSIGN_MANAGE, actorUserId, actorUserId, eventId);
    }

    public boolean canCleanupEventResourceAssignments(String eventId, String actorUserId) {
        String normalizedEventId = normalizeId(eventId);
        String normalizedActorUserId = normalizeId(actorUserId);
        if (!StringUtils.hasText(normalizedEventId) || !StringUtils.hasText(normalizedActorUserId)) {
            return false;
        }
        return can(AccessPolicyKeys.RESOURCE_ASSIGN_CLEANUP, normalizedActorUserId, normalizedActorUserId, normalizedEventId);
    }

    private boolean canEventMemberAction(String policyKey, String eventId, String actorUserId, String targetUserId) {
        String normalizedEventId = normalizeId(eventId);
        String normalizedActorUserId = normalizeId(actorUserId);
        String normalizedTargetUserId = normalizeId(targetUserId);
        if (!StringUtils.hasText(normalizedEventId)
                || !StringUtils.hasText(normalizedActorUserId)
                || !StringUtils.hasText(normalizedTargetUserId)) {
            return false;
        }
        return can(policyKey, normalizedActorUserId, normalizedTargetUserId, normalizedEventId);
    }

    @Override
    public boolean hasAcceptedParticipation(String ownerType, String ownerId, String userId) {
        return memberPolicyFacts.hasAcceptedParticipation(ownerType, ownerId, userId);
    }

    @Override
    public boolean hasMemberStatus(String ownerType, String ownerId, String userId, String status) {
        return memberPolicyFacts.hasMemberStatus(ownerType, ownerId, userId, status);
    }

    @Override
    public boolean canManageMembers(String ownerType, String ownerId, String actorUserId) {
        return memberPolicyFacts.canManageMembers(ownerType, ownerId, actorUserId);
    }

    @Override
    public boolean isProtectedMember(String ownerType, String ownerId, String userId) {
        return memberPolicyFacts.isProtectedMember(ownerType, ownerId, userId);
    }

    @Override
    public boolean canManageEvent(String eventId, String actorUserId) {
        return memberPolicyFacts.canManageEvent(eventId, actorUserId);
    }

    @Override
    public boolean canTakeOverEvent(String eventId, String actorUserId) {
        return memberPolicyFacts.canTakeOverEvent(eventId, actorUserId);
    }

    @Override
    public boolean canManageAsset(String assetId, String actorUserId) {
        return memberPolicyFacts.canManageAsset(assetId, actorUserId);
    }

    @Override
    public boolean canTakeOverAsset(String assetId, String actorUserId) {
        return memberPolicyFacts.canTakeOverAsset(assetId, actorUserId);
    }
}
