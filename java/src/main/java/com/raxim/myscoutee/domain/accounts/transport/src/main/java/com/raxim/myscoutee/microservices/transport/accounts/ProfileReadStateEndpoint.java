package com.raxim.myscoutee.microservices.transport.accounts;

import com.raxim.myscoutee.domain.accounts.api.ProfileReadState;
import com.raxim.myscoutee.microservices.transport.common.ReadQueryBodies;
import com.raxim.myscoutee.microservices.transport.security.ActorDelegation;
import jakarta.servlet.http.HttpServletRequest;
import org.springframework.http.CacheControl;
import org.springframework.http.ResponseEntity;
import org.springframework.web.bind.annotation.PostMapping;
import org.springframework.web.bind.annotation.RestController;
import tools.jackson.databind.DeserializationFeature;
import tools.jackson.databind.ObjectMapper;

@RestController
public final class ProfileReadStateEndpoint {
    private final ProfileReadState owner;
    private final ActorDelegation.Verifier verifier;
    private final ObjectMapper mapper;
    public ProfileReadStateEndpoint(ProfileReadState owner, ActorDelegation.Verifier verifier, ObjectMapper mapper) {
        this.owner = owner; this.verifier = verifier; this.mapper = mapper;
    }
    @PostMapping(value = ProfileReadStateProtocol.COUNTERS, produces = "application/json")
    public ResponseEntity<?> counters(HttpServletRequest request) throws java.io.IOException {
        return ProfileRequests.counters(request, mapper, verifier, owner::queryMenuCounters);
    }
    @PostMapping(value = ProfileReadStateProtocol.EVICT, produces = "application/json")
    public ResponseEntity<?> evict(HttpServletRequest request) throws java.io.IOException {
        try {
            byte[] bytes = ReadQueryBodies.readBytes(request, ProfileReadStateProtocol.MAX_REQUEST_BYTES);
            ProfileReadStateProtocol.Eviction query;
            try {
                query = mapper.readerFor(ProfileReadStateProtocol.Eviction.class)
                        .with(DeserializationFeature.FAIL_ON_UNKNOWN_PROPERTIES).with(DeserializationFeature.FAIL_ON_TRAILING_TOKENS).readValue(bytes);
            } catch (RuntimeException invalid) { throw new ReadQueryBodies.RejectedQuery(400, "INVALID_REQUEST"); }
            if (!ProfileReadStateProtocol.valid(query)) throw new ReadQueryBodies.RejectedQuery(400, "INVALID_REQUEST");
            owner.evictUserReadCaches(query.userIds());
            return response(200, new ProfileReadStateProtocol.Receipt(true));
        } catch (ReadQueryBodies.RejectedQuery invalid) { return response(invalid.status(), new ProfileReadStateProtocol.Error(invalid.code())); }
        catch (RuntimeException unavailable) { return response(503, new ProfileReadStateProtocol.Error("PROFILE_READ_STATE_UNAVAILABLE")); }
    }
    private ResponseEntity<?> response(int status, Object body) { return ResponseEntity.status(status).cacheControl(CacheControl.noStore()).body(body); }
}
