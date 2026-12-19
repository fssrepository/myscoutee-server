package com.raxim.myscoutee.domain.community.service;

import com.raxim.myscoutee.domain.groups.api.BaseGroups;

import com.raxim.myscoutee.domain.accounts.api.DiscoveryProfile;
import com.raxim.myscoutee.domain.accounts.api.DiscoveryProfiles;
import com.raxim.myscoutee.domain.affinity.api.AccountRatings;
import com.raxim.myscoutee.domain.community.document.ServiceOffering;
import com.raxim.myscoutee.domain.community.repository.ServiceOfferingsRepository;
import com.raxim.myscoutee.domain.events.dto.CommunityMember;
import com.raxim.myscoutee.domain.events.api.CommunityMemberships;
import com.raxim.myscoutee.domain.groups.api.CommunityAuthority;

import java.time.Instant;
import java.util.*;
import java.util.stream.Collectors;
import org.springframework.stereotype.Service;
import org.springframework.http.HttpStatus;

import com.raxim.myscoutee.domain.community.dto.ServiceOfferingDtos.*;
import com.raxim.myscoutee.domain.community.dto.CommunityAnnouncementDtos.Page;

import com.raxim.myscoutee.domain.accounts.api.ProfileDistances;
import static com.raxim.myscoutee.domain.groups.api.CommunityAuthority.error;

@Service
public class ServiceOfferingsService implements com.raxim.myscoutee.domain.community.api.ServiceOfferings {
    public java.util.List<com.raxim.myscoutee.domain.community.dto.ServiceOfferingDto> visibleMetadata(String actor, java.util.Collection<String> ids) {
        if(ids.isEmpty()) return List.of();
        if(ids.size()>50) throw error(HttpStatus.BAD_REQUEST);
        return services.findAllById(ids).stream().filter(s -> BaseGroups.COMMUNITY_BASE_ID.equals(s.baseGroupId())
            && ("published".equals(s.status()) || actor.equals(s.ownerAccountId()) || s.staffAccountIds().contains(actor)))
            .map(com.raxim.myscoutee.domain.community.dto.ServiceOfferingDto::from).toList();
    }
    public static final List<String> CATEGORIES = List.of("maintenance", "plumbing", "electrical", "cleaning", "renovation", "fitness", "education", "other");
    public static final List<String> FREQUENCIES = List.of("One-time", "Daily", "Weekly", "Bi-weekly", "Monthly", "Yearly");
    private final ServiceOfferingsRepository services;
    private final CommunityAuthority access;
    private final DiscoveryProfiles users;
    private final AccountRatings rates;
    private final CommunityMemberships members;
    public ServiceOfferingsService(ServiceOfferingsRepository services, CommunityAuthority access, DiscoveryProfiles users, AccountRatings rates, CommunityMemberships members) {
        this.services=services;this.access=access;this.users=users;this.rates=rates;this.members=members;
    }
    public String actor(String userId) {return access.actor(userId);}
    public ServiceOffering visible(String actor,String id) {
        var s=services.findById(id).orElseThrow(()->error(HttpStatus.NOT_FOUND));
        if (!BaseGroups.COMMUNITY_BASE_ID.equals(s.baseGroupId()) || !s.ownerAccountId().equals(actor) && !"published".equals(s.status())) throw error(HttpStatus.NOT_FOUND);
        return s;
    }
    private DiscoveryProfile profile(String account) {
        return users.findByWorkspaceGroupIdAndAccountUserIdIn(BaseGroups.COMMUNITY_BASE_ID,List.of(account))
            .stream().findFirst().orElseThrow(()->error(HttpStatus.NOT_FOUND));
    }
    public Item detail(String actor,String id) {
        var s=visible(actor,id);var viewer=profile(actor);
        return dto(actor,s,s.ownerAccountId().equals(actor)?viewer:profile(s.ownerAccountId()),viewer,ratingByOwner(viewer));
    }
    public Page<Item> page(String actor,String scope,String status,String category,String search,Double distance,int pageSize,String cursor) {
        return page(actor,scope,status,category,search,distance,pageSize,cursor,null);
    }
    public Page<Item> page(String actor,String scope,String status,String category,String search,Double distance,int pageSize,String cursor,List<String> serviceIds) {
        if(serviceIds!=null&&serviceIds.size()>100)throw error(HttpStatus.BAD_REQUEST);
        boolean own="own".equals(scope);
        if (!Set.of("own","discover","all").contains(scope) || !Set.of("draft","published","trash").contains(status)
            || distance!=null && (!Double.isFinite(distance)||distance<1||distance>20000)) throw error(HttpStatus.BAD_REQUEST);
        List<ServiceOffering> records;
        if (serviceIds != null) {
            records = services.findByBaseGroupIdAndStatusAndIdIn(BaseGroups.COMMUNITY_BASE_ID, own ? status : "published", serviceIds);
        } else {
            records = own ? services.findByBaseGroupIdAndOwnerAccountIdAndStatus(BaseGroups.COMMUNITY_BASE_ID, actor, status)
                    : services.findByBaseGroupIdAndStatus(BaseGroups.COMMUNITY_BASE_ID, "published");
        }
        String needle=search==null?"":search.trim().toLowerCase(Locale.ROOT);
        records=records.stream().filter(s -> !own || actor.equals(s.ownerAccountId()))
            .filter(s->!"discover".equals(scope)||!actor.equals(s.ownerAccountId()))
            .filter(s->category==null||category.isBlank()||category.equals(s.category()))
            .filter(s->needle.isEmpty()||(s.title()+"\n"+s.description()).toLowerCase(Locale.ROOT).contains(needle)).toList();
        var accounts = new LinkedHashSet<String>();
        accounts.add(actor);
        records.forEach(s -> accounts.add(s.ownerAccountId()));
        var profiles = users.findByWorkspaceGroupIdAndAccountUserIdIn(BaseGroups.COMMUNITY_BASE_ID, List.copyOf(accounts))
                .stream().collect(Collectors.toMap(DiscoveryProfile::getAccountUserId, u -> u));
        var viewer = profiles.get(actor);
        if (viewer == null) throw error(HttpStatus.NOT_FOUND);

        // Multiple offerings from the same provider share the same rounded distance.
        var distances = new HashMap<String, Double>();
        for (var profile : profiles.values()) {
            if (Set.of("inactive","blocked","deleted").contains(Objects.toString(profile.getProfileStatus(), ""))) continue;
            Double km = ProfileDistances.distance(profile, viewer);
            if (distance == null || km != null && km <= distance) distances.put(profile.getAccountUserId(), km);
        }
        boolean discover = "discover".equals(scope);
        var rows = records.stream().filter(s -> distances.containsKey(s.ownerAccountId()))
                .filter(s -> !discover || s.maxDistanceKm() == null || distances.get(s.ownerAccountId()) != null
                        && distances.get(s.ownerAccountId()) <= s.maxDistanceKm())
                .filter(s -> !discover || s.languages().isEmpty() || viewer.getLanguages() != null
                        && s.languages().stream().anyMatch(viewer.getLanguages()::contains))
                .sorted(own ? Comparator.comparing(ServiceOffering::updatedAtIso).reversed().thenComparing(ServiceOffering::id)
                        : Comparator.comparing((ServiceOffering s) -> distances.get(s.ownerAccountId()),
                                Comparator.nullsLast(Comparator.naturalOrder())).thenComparing(ServiceOffering::id))
                .toList();
        int page=CommunityCasesService.page(cursor),size=Math.max(1,Math.min(50,pageSize)),start=(int)Math.min((long)page*size,rows.size()),end=Math.min(start+size,rows.size());
        if (start == end) return new Page<>(List.of(), rows.size(), null);
        var ratings = ratingByOwner(viewer);
        var items = rows.subList(start, end).stream().map(s -> dto(actor, s, profiles.get(s.ownerAccountId()),
                distances.get(s.ownerAccountId()), ratings)).toList();
        return new Page<>(items,rows.size(),end<rows.size()?""+(page+1):null);
    }
    private Map<String,Double> ratingByOwner(DiscoveryProfile viewer) {
        return rates.scoresGiven(viewer.getUserId());
    }
    private Item dto(String actor,ServiceOffering s,DiscoveryProfile owner,DiscoveryProfile viewer,Map<String,Double> ratings) {
        return dto(actor, s, owner, ProfileDistances.distance(owner, viewer), ratings);
    }
    private Item dto(String actor, ServiceOffering s, DiscoveryProfile owner, Double distanceKm, Map<String,Double> ratings) {
        if(!s.ownerAccountId().equals(actor)&&Set.of("inactive","blocked","deleted").contains(Objects.toString(owner.getProfileStatus(),"")))throw error(HttpStatus.NOT_FOUND);
        return new Item(com.raxim.myscoutee.domain.community.dto.ServiceOfferingDto.from(s),owner.getUserId(),owner.getName(),owner.getImages()==null||owner.getImages().isEmpty()?null:owner.getImages().getFirst(),
            distanceKm,ratings.getOrDefault(owner.getUserId(),0d),s.ownerAccountId().equals(actor));
    }
    public Item save(String actor,Save r) {
        validate(actor,r);var old=r.id()==null?null:visible(actor,r.id());
        if(old!=null&&(!actor.equals(old.ownerAccountId())||"trash".equals(old.status())))throw error(HttpStatus.FORBIDDEN);
        if(old!=null&&!Objects.equals(old.version(),r.version()))throw error(HttpStatus.CONFLICT);
        var viewer=profile(actor);
        if (r.imageUrls().stream().anyMatch(url -> !com.raxim.myscoutee.domain.media.api.MediaAccessPaths.ownedImageReference(url, viewer.getUserId()))) throw error(HttpStatus.BAD_REQUEST);
        String now=Instant.now().toString();
        var s=persist(new ServiceOffering(old==null?UUID.randomUUID().toString():old.id(),BaseGroups.COMMUNITY_BASE_ID,actor,
            r.title().trim(),r.description().trim(),r.category(),List.copyOf(r.imageUrls()),r.maxDistanceKm(),r.languages().stream().distinct().toList(),r.staffAccountIds().stream().distinct().toList(),
            r.slotsEnabled(),r.slotsEnabled()?Instant.parse(r.startAtIso()).toString():null,r.slotsEnabled()?Instant.parse(r.endAtIso()).toString():null,r.frequency(),r.durationMinutes(),List.copyOf(r.slotTemplates()),r.pricing(),
            old==null?"draft":old.status(),old==null?now:old.createdAtIso(),now,old==null?null:old.version(),Objects.toString(r.sourceLink(), "").trim()));
        return dto(actor,s,viewer,viewer,Map.of());
    }
    public Item action(String actor,String id,Command r) {
        var s=visible(actor,id);if(!s.ownerAccountId().equals(actor))throw error(HttpStatus.FORBIDDEN);
        // Commands use current state; editor saves and concurrent persistence retain version guards.
        String status=switch(Objects.toString(r.action(),"")) {
            case "publish" -> "draft".equals(s.status())?"published":null;
            case "unpublish" -> "published".equals(s.status())?"draft":null;
            case "trash" -> !"trash".equals(s.status())?"trash":null;
            case "restore" -> "trash".equals(s.status())?"draft":null;
            default -> null;};
        if(status==null)throw error(HttpStatus.BAD_REQUEST);
        var viewer=profile(actor);
        var saved=persist(new ServiceOffering(s.id(),s.baseGroupId(),s.ownerAccountId(),s.title(),s.description(),s.category(),s.imageUrls(),s.maxDistanceKm(),s.languages(),s.staffAccountIds(),
            s.slotsEnabled(),s.startAtIso(),s.endAtIso(),s.frequency(),s.durationMinutes(),s.slotTemplates(),s.pricing(),status,s.createdAtIso(),Instant.now().toString(),s.version(),s.sourceLink()));
        return dto(actor,saved,viewer,viewer,Map.of());
    }
    private ServiceOffering persist(ServiceOffering s) {try{return services.save(s);}catch(org.springframework.dao.OptimisticLockingFailureException ex){throw error(HttpStatus.CONFLICT);}}
    private void validate(String actor,Save r) {
        if(r.title()==null||r.title().isBlank()||r.title().trim().length()>120||r.description()==null||r.description().length()>120
            ||r.category()==null||!CATEGORIES.contains(r.category())||r.imageUrls()==null||r.imageUrls().size()>4||r.imageUrls().stream().anyMatch(Objects::isNull)
            ||r.languages()==null||r.languages().size()>20||r.languages().stream().anyMatch(Objects::isNull)||r.staffAccountIds()==null||r.staffAccountIds().isEmpty()||r.staffAccountIds().size()>100
            ||r.maxDistanceKm()!=null&&(!Double.isFinite(r.maxDistanceKm())||r.maxDistanceKm()<1||r.maxDistanceKm()>20000)
            ||r.frequency()==null||!FREQUENCIES.contains(r.frequency())||r.durationMinutes()<5||r.durationMinutes()>1440||r.slotTemplates()==null||r.slotTemplates().size()>366)throw error(HttpStatus.BAD_REQUEST);
        var roster=members.acceptedAccounts(BaseGroups.COMMUNITY_BASE_ID, r.staffAccountIds(), 100);
        if(!roster.containsAll(r.staffAccountIds()))throw error(HttpStatus.BAD_REQUEST);
        if(r.slotsEnabled())try {
            var start=Instant.parse(r.startAtIso());var end=Instant.parse(r.endAtIso());
            if(!end.isAfter(start)||r.slotTemplates().isEmpty())throw error(HttpStatus.BAD_REQUEST);
            var slotIds=new HashSet<String>();
            for(var slot:r.slotTemplates()) {
                if(slot==null||slot.id()==null||slot.id().isBlank()||!slotIds.add(slot.id())||slot.startAt()==null||slot.subEventDefinitions()!=null&&!slot.subEventDefinitions().isEmpty())throw error(HttpStatus.BAD_REQUEST);
                Instant.parse(slot.startAt());
                if(slot.overrideDate()!=null&&!slot.overrideDate().isBlank())java.time.LocalDate.parse(slot.overrideDate());
            }
        }catch(java.time.DateTimeException|NullPointerException ex){throw error(HttpStatus.BAD_REQUEST);}
    }
}
