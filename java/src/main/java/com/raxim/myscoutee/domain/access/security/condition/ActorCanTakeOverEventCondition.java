package com.raxim.myscoutee.domain.access.security.condition;

import org.springframework.stereotype.Component;

import com.raxim.myscoutee.domain.access.security.AccessPolicyCondition;
import com.raxim.myscoutee.domain.access.security.AccessPolicyContext;
import com.raxim.myscoutee.domain.access.api.ResourcePermissions;

@Component
public class ActorCanTakeOverEventCondition implements AccessPolicyCondition<ResourcePermissions> {
    @Override
    public String name() {
        return "actorCanTakeOverEvent";
    }

    @Override
    public boolean matches(AccessPolicyContext context, ResourcePermissions data) {
        return data.canTakeOverEvent(context.resourceId(), context.actorUserId());
    }
}
