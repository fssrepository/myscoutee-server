package com.raxim.myscoutee.domain.affinity.service;

import com.raxim.myscoutee.common.config.mongo.ScheduledMongoSessionRunner;
import com.raxim.myscoutee.domain.affinity.service.UserAffinityEdgeService.PairKey;
import com.raxim.myscoutee.domain.affinity.document.UserRate;
import jakarta.annotation.PostConstruct;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeSet;
import org.springframework.data.domain.Sort;
import org.springframework.data.mongodb.core.BulkOperations;
import org.springframework.data.mongodb.core.FindAndReplaceOptions;
import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.data.mongodb.core.aggregation.Aggregation;
import org.springframework.data.mongodb.core.query.Criteria;
import org.springframework.data.mongodb.core.query.Query;
import org.springframework.stereotype.Service;
import org.springframework.util.StringUtils;

@Service
public class PairRatingProjectionService {
    private final MongoTemplate mongo;
    private final ScheduledMongoSessionRunner databases;

    public PairRatingProjectionService(MongoTemplate mongo, ScheduledMongoSessionRunner databases) {
        this.mongo = mongo;
        this.databases = databases;
    }

    @PostConstruct
    void initialize() {
        databases.runAcrossConfiguredDatabases(() -> rebuild(mongo, new Criteria()));
    }

    private static PairKey key(UserRate rate) {
        if (StringUtils.hasText(rate.getCampaignId())) return null;
        return "pair".equals(rate.getMode())
                ? PairKey.of(rate.getRelatedUserId(), rate.getSecondaryRelatedUserId())
                : PairKey.of(rate.getOwnerUserId(), rate.getRelatedUserId());
    }

    // Imports bypass sync. Sort before streaming so each batch contains complete pairs, including old summaries.
    static void rebuild(MongoTemplate mongo, Criteria scope) {
        var pipeline = Aggregation.newAggregation(
                Aggregation.match(scope.and("mode").in("pair", "single").and("campaignId").is(null)),
                Aggregation.stage("""
                    { "$set": { "a": { "$cond": [ { "$eq": ["$mode", "pair"] }, "$secondaryRelatedUserId", "$ownerUserId" ] } } }
                    """),
                Aggregation.stage("""
                    { "$set": { "left": { "$min": ["$relatedUserId", "$a"] },
                                "right": { "$max": ["$relatedUserId", "$a"] } } }
                    """),
                Aggregation.sort(Sort.Direction.ASC, "left", "right"))
                .withOptions(Aggregation.newAggregationOptions().allowDiskUse(true).build());
        var batch = new LinkedHashMap<PairKey, List<UserRate>>();
        try (var rows = mongo.aggregateStream(pipeline, "userRates", UserRate.class)) {
            rows.forEach(row -> {
                PairKey key = key(row);
                if (key == null) return;
                if (batch.size() >= 250 && !batch.containsKey(key)) {
                    write(mongo, List.of(), batch);
                    batch.clear();
                }
                batch.computeIfAbsent(key, ignored -> new ArrayList<>()).add(row);
            });
        }
        write(mongo, List.of(), batch);
    }

    static void saveBatch(MongoTemplate mongo, List<UserRate> rates, List<UserRate> evidence) {
        var affected = new LinkedHashMap<PairKey, List<UserRate>>();
        var replaced = new HashSet<String>();
        for (var rate : rates) {
            var key = key(rate);
            if (key != null) affected.computeIfAbsent(key, ignored -> new ArrayList<>()).add(rate);
            replaced.add(rate.getId());
        }
        for (var rate : evidence) {
            if (replaced.contains(rate.getId()) || Boolean.TRUE.equals(rate.getAggregated())) continue;
            var rows = affected.get(key(rate));
            if (rows != null) rows.add(rate);
        }
        write(mongo, rates, affected);
    }

    private static void write(MongoTemplate mongo, List<UserRate> rates, Map<PairKey, List<UserRate>> pairs) {
        var bulk = mongo.bulkOps(BulkOperations.BulkMode.ORDERED, UserRate.class);
        var upsert = FindAndReplaceOptions.options().upsert();
        for (var rate : rates) bulk.replaceOne(Query.query(Criteria.where("_id").is(rate.getId())), rate, upsert);
        boolean changed = !rates.isEmpty();
        for (var entry : pairs.entrySet()) {
            var rows = entry.getValue();
            if (rows.stream().noneMatch(r -> "pair".equals(r.getMode()))) continue;
            String id = "pair-average:" + entry.getKey().pairKey();
            var query = Query.query(Criteria.where("_id").is(id));
            var summary = aggregate(id, rows);
            if (summary == null) bulk.remove(query);
            else bulk.replaceOne(query, summary, upsert);
            changed = true;
        }
        if (changed) bulk.execute();
    }

    private static double score(UserRate row) {
        Double value = row.getScoreGiven();
        if (value == null || value <= 0) value = row.getScoreReceived();
        return value != null && Double.isFinite(value) && value >= 1 && value <= 10 ? value : 0;
    }

    static UserRate aggregate(String summaryId, List<UserRate> rows) {
        var latestFirst = Comparator.comparing((UserRate row) -> String.valueOf(row.getUpdatedDate()))
                .thenComparing(row -> String.valueOf(row.getId())).reversed();
        var votes = new LinkedHashMap<String, UserRate>();
        rows.stream().filter(row -> "pair".equals(row.getMode()) && !StringUtils.hasText(row.getCampaignId())
                && !Boolean.TRUE.equals(row.getAggregated()) && StringUtils.hasText(row.getOwnerUserId()) && score(row) > 0)
                .sorted(latestFirst).forEach(row -> votes.putIfAbsent(row.getOwnerUserId(), row));
        if (votes.isEmpty()) return null;

        var latest = votes.values().iterator().next();
        String a = latest.getRelatedUserId(), b = latest.getSecondaryRelatedUserId();
        var connections = new TreeSet<String>();
        var criteria = new LinkedHashMap<String, Double>();
        int detailed = 0;
        double total = 0;
        boolean social = false;
        for (var vote : votes.values()) {
            String voter = vote.getOwnerUserId();
            total += score(vote);
            if ("separated-friends".equals(vote.getSocialContext())) {
                social = true;
                String bridge = voter.equals(a) || voter.equals(b) ? vote.getBridgeUserId() : voter;
                if (StringUtils.hasText(bridge) && !bridge.equals(a) && !bridge.equals(b)) connections.add(bridge);
            }
            var detail = vote.getRatingSnapshots() == null ? null : vote.getRatingSnapshots().get(voter);
            if (detail != null && "dating-pair".equals(detail.profileType())
                    && UserRatesService.validRatingSnapshot(UserRatesService.toRatingSnapshot(detail), score(vote))) {
                detail.criteria().forEach((id, value) -> criteria.merge(id, value, Double::sum));
                detailed++;
            }
        }
        UserRate.RatingSnapshot snapshot = null;
        if (detailed > 0) {
            int count = detailed;
            criteria.replaceAll((id, sum) -> sum / count);
            snapshot = new UserRate.RatingSnapshot(1, "dating-pair", criteria,
                    criteria.values().stream().mapToDouble(Double::doubleValue).average().orElseThrow());
        }
        var rated = new TreeSet<String>();
        for (var row : rows) {
            if (!"single".equals(row.getMode()) || StringUtils.hasText(row.getCampaignId())) continue;
            if (row.getScoreGiven() != null && row.getScoreGiven() > 0) rated.add(row.getOwnerUserId());
            if (row.getScoreReceived() != null && row.getScoreReceived() > 0) rated.add(row.getRelatedUserId());
        }
        var summary = new UserRate();
        summary.setId(summaryId);
        summary.setMode("pair");
        summary.setAggregated(true);
        summary.setRelatedUserId(a.compareTo(b) < 0 ? a : b);
        summary.setSecondaryRelatedUserId(a.compareTo(b) < 0 ? b : a);
        summary.setRatedUserIds(List.copyOf(rated));
        summary.setVoteCount(votes.size());
        summary.setDetailedVoteCount(detailed);
        summary.setScoreReceived(total / votes.size());
        if (snapshot != null) summary.setRatingSnapshots(Map.of("aggregate", snapshot));
        summary.setSocialContext(social ? "separated-friends" : null);
        summary.setBridgeUserId(connections.isEmpty() ? null : connections.first());
        summary.setBridgeCount(connections.size());
        summary.setCreatedDate(latest.getCreatedDate() == null ? latest.getUpdatedDate() : latest.getCreatedDate());
        summary.setUpdatedDate(latest.getUpdatedDate());
        summary.setDistanceMetersExact(latest.getDistanceMetersExact());
        return summary;
    }
}
