package com.raxim.myscoutee.microservices.transport.accounts;

import java.util.List;
import com.raxim.myscoutee.domain.accounts.api.ProfileSummaries;
import com.raxim.myscoutee.domain.accounts.api.ProfileSummary;
import com.raxim.myscoutee.domain.accounts.dto.ProfileSummaryDto;
import com.raxim.myscoutee.microservices.transport.common.ReadQueryBodies;
import jakarta.servlet.http.HttpServletRequest;
import org.springframework.http.*;
import org.springframework.web.bind.annotation.*;
import tools.jackson.databind.*;

@RestController
public final class ProfileSummariesEndpoint {
    private final ProfileSummaries owner;
    private static final ReadQueryBodies.OwnerRequests REQUESTS = new ReadQueryBodies.OwnerRequests(
            ProfileSummariesProtocol.MAX_REQUEST_BYTES, false, "PROFILE_SUMMARIES_UNAVAILABLE", ProfileSummariesProtocol.Error::new);
    private final ObjectMapper mapper;
    public ProfileSummariesEndpoint(ProfileSummaries owner, ObjectMapper mapper) { this.owner = owner; this.mapper = mapper; }
    @PostMapping(value = ProfileSummariesProtocol.STATUS, produces = "application/json")
    public ResponseEntity<?> status(HttpServletRequest request) throws java.io.IOException {
        return REQUESTS.read(request, mapper, ProfileSummariesProtocol.StatusQuery.class, ProfileSummariesProtocol::valid,
                query -> summaries(owner.findByProfileStatus(query.status())));
    }
    @PostMapping(value = ProfileSummariesProtocol.SINGLE, produces = "application/json")
    public ResponseEntity<?> single(HttpServletRequest request) throws java.io.IOException {
        return REQUESTS.read(request, mapper, ProfileSummariesProtocol.SingleQuery.class, ProfileSummariesProtocol::valid,
                query -> new ProfileSummariesProtocol.SingleResult(true,
                        owner.findByUserId(query.userId()).map(ProfileSummaryDto::from).orElse(null)));
    }
    @PostMapping(value = ProfileSummariesProtocol.BATCH, produces = "application/json")
    public ResponseEntity<?> batch(HttpServletRequest request) throws java.io.IOException {
        return REQUESTS.read(request, mapper, ProfileSummariesProtocol.BatchQuery.class, ProfileSummariesProtocol::valid,
                query -> summaries(owner.findByUserIdIn(query.ids())));
    }
    @PostMapping(value = ProfileSummariesProtocol.WORKSPACE, produces = "application/json")
    public ResponseEntity<?> workspace(HttpServletRequest request) throws java.io.IOException {
        return REQUESTS.read(request, mapper, ProfileSummariesProtocol.WorkspaceQuery.class, ProfileSummariesProtocol::valid,
                query -> summaries(owner.findByWorkspaceGroupIdAndAccountUserIdIn(query.groupId(), query.accounts())));
    }
    @PostMapping(value = ProfileSummariesProtocol.WORKSPACE_ALL, produces = "application/json")
    public ResponseEntity<?> workspaceAll(HttpServletRequest request) throws java.io.IOException {
        return REQUESTS.read(request, mapper, ProfileSummariesProtocol.WorkspaceAllQuery.class, ProfileSummariesProtocol::valid,
                query -> summaries(owner.findByWorkspaceGroupId(query.groupId())));
    }
    @PostMapping(value = ProfileSummariesProtocol.COUNT, produces = "application/json")
    public ResponseEntity<?> count(HttpServletRequest request) throws java.io.IOException {
        return REQUESTS.read(request, mapper, ProfileSummariesProtocol.BatchQuery.class, ProfileSummariesProtocol::valid,
                query -> owner.countByUserIdIn(query.ids()));
    }
    @PostMapping(value = ProfileSummariesProtocol.PAGE, produces = "application/json")
    public ResponseEntity<?> page(HttpServletRequest request) throws java.io.IOException {
        return REQUESTS.read(request, mapper, ProfileSummariesProtocol.PageQuery.class, ProfileSummariesProtocol::valid,
                query -> summaries(owner.pageByUserIdIn(query.ids(), query.offset(), query.limit())));
    }
    @PostMapping(value = ProfileSummariesProtocol.CONTACTS, produces = "application/json")
    public ResponseEntity<?> contacts(HttpServletRequest request) throws java.io.IOException {
        return REQUESTS.read(request, mapper, ProfileSummariesProtocol.SingleQuery.class, ProfileSummariesProtocol::valid,
                query -> java.util.Objects.requireNonNull(owner.savedContactIds(query.userId())));
    }
    @PostMapping(value = ProfileSummariesProtocol.PAYMENT_MEMBERS, produces = "application/json")
    public ResponseEntity<?> paymentMembers(HttpServletRequest request) throws java.io.IOException {
        return REQUESTS.read(request, mapper, ProfileSummariesProtocol.PaymentMembersQuery.class, ProfileSummariesProtocol::valid,
                query -> owner.paymentMemberSummaries(query.workspace(), query.actor(), query.page(), query.size()));
    }
    private List<ProfileSummaryDto> summaries(List<? extends ProfileSummary> values) {
        return values.stream().map(value -> value == null ? null : ProfileSummaryDto.from(value)).toList();
    }
}
