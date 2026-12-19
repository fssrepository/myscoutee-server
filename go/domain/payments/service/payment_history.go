package service

import (
	"cmp"
	"context"
	"maps"
	"slices"
	"strconv"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	shared "github.com/fssrepository/myscoutee-server/go/common/dto"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

func historyFilter(uid, direction, other string) bson.M {
	payer := bson.M{"userId": uid}
	recipient := bson.M{"recipientUserId": uid, "userId": bson.M{"$ne": uid}}
	if other != "" {
		payer["recipientUserId"] = other
		if other == uid {
			recipient = nil
		} else {
			recipient["userId"] = other
		}
	}
	if direction != "all" {
		expense, income := bson.M{"$ne": "refund"}, bson.M{"$eq": "refund"}
		if direction == "income" {
			expense, income = income, expense
		}
		payer["auditKind"] = expense
		if recipient != nil {
			recipient["auditKind"] = income
		}
	}
	if recipient == nil {
		return payer
	}
	return bson.M{"$or": bson.A{payer, recipient}}
}

func PaymentHistory(ctx context.Context, db *mongo.Database, uid, method, direction, other string, page, size int) (bson.M, int) {
	var query bson.M
	if method != "" {
		if _, status := userCard(ctx, db, uid, method, false); status != 200 {
			return nil, status
		}
		query = bson.M{"userId": uid, "paymentMethodId": strings.TrimSpace(method)}
	} else {
		direction = strings.ToLower(strings.TrimSpace(cmp.Or(direction, "all")))
		if !slices.Contains([]string{"all", "expenses", "income"}, direction) {
			return nil, 400
		}
		query = historyFilter(uid, direction, strings.TrimSpace(other))
	}
	size = max(1, min(50, size))
	page = max(0, page)
	from := min(int64(page)*int64(size), int64(2147483647))
	payments := db.Collection("payments")
	// Preserve the numbered Java pages. Only IDs participate in selection, with one query for total and page.
	cur, err := payments.Aggregate(ctx, mongo.Pipeline{
		{{Key: "$match", Value: query}}, {{Key: "$sort", Value: bson.D{{Key: "createdDate", Value: -1}, {Key: "_id", Value: 1}}}},
		{{Key: "$facet", Value: bson.M{
			"count": bson.A{bson.M{"$count": "total"}},
			"page":  bson.A{bson.M{"$limit": from + int64(size)}, bson.M{"$group": bson.M{"_id": nil, "ids": bson.M{"$push": "$_id"}}}, bson.M{"$project": bson.M{"ids": bson.M{"$slice": bson.A{"$ids", int32(from), size}}}}}}}},
	})
	if err != nil {
		return nil, 503
	}
	defer cur.Close(ctx)
	var meta struct {
		Count []struct{ Total int64 }
		Page  []struct{ IDs bson.A }
	}
	if !cur.Next(ctx) || cur.Decode(&meta) != nil {
		return nil, 503
	}
	total := int64(0)
	if len(meta.Count) > 0 {
		total = meta.Count[0].Total
	}
	var rows []bson.M
	if len(meta.Page) > 0 && len(meta.Page[0].IDs) > 0 {
		query["_id"] = bson.M{"$in": meta.Page[0].IDs}
		rows, err = store.Find[bson.M](ctx, payments, query, options.Find().SetSort(bson.D{{Key: "createdDate", Value: -1}, {Key: "_id", Value: 1}}))
		if err != nil {
			return nil, 503
		}
	}
	result, status := historyResponse(ctx, db, uid, rows)
	if status != 200 {
		return nil, status
	}
	result["total"], result["nextCursor"] = total, nil
	if from+int64(len(rows)) < total {
		result["nextCursor"] = strconv.Itoa(page + 1)
	}
	return result, 200
}
func historyMutation(ctx context.Context, db *mongo.Database, uid string, payment bson.M) (bson.M, int) {
	rows := []bson.M{payment}
	if id := text(payment, "supersedesPaymentId"); payment["auditKind"] == "refund" && id != "" {
		original, status := paymentRecord(ctx, db, id)
		if status != 200 && status != 404 {
			return nil, status
		}
		if original != nil && (uid == text(original, "userId") || uid == text(original, "recipientUserId")) {
			rows = append(rows, original)
		}
	}
	result, status := historyResponse(ctx, db, uid, rows)
	if status == 200 {
		result["item"] = result["items"].([]bson.M)[0]
	}
	return result, status
}
func historyResponse(ctx context.Context, db *mongo.Database, uid string, rows []bson.M) (bson.M, int) {
	items, err := historyItems(ctx, db, uid, rows)
	if err != nil {
		return nil, 503
	}
	summary, err := store.One[bson.M](db.Collection("users").FindOne(ctx, bson.M{"userId": uid}, options.FindOne().SetProjection(bson.M{"paymentSpentTotals": 1, "paymentIncomeTotals": 1, "paymentRefundsPending": 1})))
	if err != nil {
		return nil, 503
	}
	if summary == nil {
		summary = new(bson.M)
	}
	normalized := func(key string, spent bool) bson.M {
		values, _ := (*summary)[key].(bson.M)
		result := bson.M{}
		for k := range values {
			n := paymentAmount(values, k)
			if spent {
				k = strings.ToUpper(strings.TrimSpace(k))
				if n <= 0 || !currencyCode.MatchString(k) {
					continue
				}
			}
			result[k] = n
		}
		return result
	}
	euros, err := PaymentSummary(ctx, db, uid, false)
	if err != nil {
		return nil, 503
	}
	return bson.M{"items": items, "spendingTotals": normalized("paymentSpentTotals", true), "incomeTotals": normalized("paymentIncomeTotals", false), "pendingRefundCount": account.Count((*summary)["paymentRefundsPending"]), "euroSummary": euros}, 200
}

func historyParty(row bson.M, uid string) (string, string) {
	if text(row, "userId") == uid {
		return text(row, "recipientUserId"), text(row, "receiptRecipientName")
	}
	return text(row, "userId"), text(row, "receiptPayerName")
}
func refundable(row bson.M) bool {
	return slices.Contains([]string{"authorized", "captured", "approved", "partially_refunded"}, strings.ToLower(text(row, "status")))
}
func paymentParticipants(ctx context.Context, db *mongo.Database, ids bson.A) ([]bson.M, error) {
	return store.Find[bson.M](ctx, db.Collection("users"), bson.M{"userId": bson.M{"$in": ids}, "deletedAtIso": bson.M{"$in": bson.A{nil, ""}}}, options.Find().SetProjection(bson.M{"userId": 1, "name": 1, "workspaceGroupId": 1}))
}
func historyItems(ctx context.Context, db *mongo.Database, uid string, rows []bson.M) ([]bson.M, error) {
	var linkedIDs, cardIDs, missingNames bson.A
	for _, row := range rows {
		if party, name := historyParty(row, uid); name == "" && party != "" {
			missingNames = append(missingNames, party)
		}
		if id := text(row, "paymentMethodId"); id != "" {
			cardIDs = append(cardIDs, store.MongoID(id))
		}
		if row["auditKind"] != "refund" {
			linkedIDs = append(linkedIDs, "refund:"+paymentID(row))
		} else if id := text(row, "supersedesPaymentId"); id != "" {
			linkedIDs = append(linkedIDs, store.MongoID(id))
		}
	}
	names := map[string]string{}
	if len(missingNames) > 0 {
		list, err := paymentParticipants(ctx, db, missingNames)
		if err != nil {
			return nil, err
		}
		for _, u := range list {
			names[text(u, "userId")] = text(u, "name")
		}
	}
	load := func(collection string, ids bson.A, fields bson.M) (map[string]bson.M, error) {
		result := map[string]bson.M{}
		if len(ids) > 0 {
			list, err := store.Find[bson.M](ctx, db.Collection(collection), bson.M{"_id": bson.M{"$in": ids}}, options.Find().SetProjection(fields))
			if err != nil {
				return nil, err
			}
			for _, v := range list {
				result[paymentID(v)] = v
			}
		}
		return result, nil
	}
	links, err := load("payments", linkedIDs, bson.M{"auditKind": 1, "amount": 1})
	if err != nil {
		return nil, err
	}
	methods, err := load(cards, cardIDs, bson.M{"providerPaymentMethodRef": 0})
	if err != nil {
		return nil, err
	}
	items := make([]bson.M, 0, len(rows))
	for _, row := range rows {
		id, owner := paymentID(row), text(row, "userId")
		isRefund := row["auditKind"] == "refund"
		direction := "income"
		if (uid == owner) != isRefund {
			direction = "expense"
		}
		request := cmp.Or(text(row, "refundRequestStatus"), "none")
		party, name := historyParty(row, uid)
		item := bson.M{"id": id, "direction": direction, "failureReason": row["lastGatewayError"], "createdAtIso": row["createdDate"], "refundRequestStatus": request,
			"canRequestRefund": false, "canApproveRefund": direction == "expense" && isRefund && request == "pending", "refundPreview": nil, "paymentMethod": nil, "note": row["receiptNote"],
			"counterpartyName": optional(cmp.Or(name, names[party])), "counterpartyUserId": optional(party), "contextAssetId": nil, "serviceContext": "event", "contextEventId": row["sourceId"]}
		for _, field := range []string{"sourceId", "paymentMethodId", "provider", "status", "amount", "currency", "bookingStatus", "auditKind", "fulfillmentKind", "checkoutSessionId", "recipientUserId", "contextSubEventId", "refundRequestedAtIso"} {
			item[field] = row[field]
		}
		switch row["fulfillmentKind"] {
		case "cash-receipt":
			item["serviceContext"], item["contextEventId"] = nil, nil
		case "client":
			item["serviceContext"], item["contextEventId"], item["contextAssetId"] = "asset", row["contextEventId"], row["sourceId"]
		}
		if card := methods[text(row, "paymentMethodId")]; card != nil && owner != "" && text(card, "userId") == owner {
			item["paymentMethod"] = savedCard(card)
		}
		if !isRefund || request == "pending" {
			source := row
			if isRefund && row["refundRuleId"] != "event-terms-changed" {
				if origin := links[text(row, "supersedesPaymentId")]; origin["amount"] != nil {
					source = maps.Clone(row)
					source["amount"] = origin["amount"]
				}
			}
			preview, err := historyPreview(source, true)
			if err != nil {
				return nil, err
			}
			item["refundPreview"] = preview
			item["canRequestRefund"] = direction == "expense" && (text(row, "auditKind") == "" || row["auditKind"] == "payment") && refundable(row) && links["refund:"+id]["auditKind"] != "refund" && request == "none" && row["refundRequestedTargetAmount"] == nil && preview.RefundableAmount > 0
		}
		items = append(items, item)
	}
	return items, nil
}
func historyPreview(row bson.M, useStored bool) (RefundPreview, error) {
	var policy *shared.PricingCancellationPolicy
	if row["cancellationPolicy"] != nil {
		raw, err := bson.Marshal(row["cancellationPolicy"])
		if err != nil {
			return RefundPreview{}, err
		}
		policy = &shared.PricingCancellationPolicy{}
		if err = bson.Unmarshal(raw, policy); err != nil {
			return RefundPreview{}, err
		}
	}
	return paymentRefundPreview(row, policy, time.Now().UTC(), useStored), nil
}
