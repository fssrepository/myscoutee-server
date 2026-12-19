package service

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/domain/integrations/repository"
	"io"
	"math"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"os"
	"slices"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/integrations/api"
	"github.com/fssrepository/myscoutee-base/server/go/domain/integrations/document"
	integrations "github.com/fssrepository/myscoutee-base/server/go/domain/integrations/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const webhookSubscriptions = "integrationWebhookSubscriptions"

func EnsureWebhookIndexes(ctx context.Context, db *mongo.Database) error {
	_, err := db.Collection(webhookSubscriptions).Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "tokenId", Value: 1}, {Key: "clientId", Value: 1}}, Options: options.Index().SetName("integration_webhook_token_client").SetUnique(true)},
		{Keys: bson.D{{Key: "ownerUserId", Value: 1}, {Key: "enabled", Value: 1}}, Options: options.Index().SetName("integration_webhook_owner_enabled")},
	})
	return err
}

func watchTypes(values []string) ([]string, bool) {
	if len(values) == 0 {
		return []string{integrations.EventChanged, integrations.AssetChanged}, true
	}
	result := []string{}
	for _, value := range values {
		name := strings.TrimSpace(value)
		switch name {
		case integrations.EventChanged, integrations.AssetChanged, integrations.EventEncounters:
			if !slices.Contains(result, name) {
				result = append(result, name)
			}
		default:
			return nil, false
		}
	}
	return result, true
}

// Use the validated addresses for the connection as well as the preflight.
func watchURL(ctx context.Context, value string) (*url.URL, []netip.Addr, error) {
	invalid := errors.New("invalid callback URL")
	u, err := url.Parse(strings.TrimSpace(value))
	if err != nil || u.Hostname() == "" || u.User != nil || strings.ContainsAny(strings.TrimSpace(value), "# \t\r\n\\") ||
		(u.Scheme != "https" && !(u.Scheme == "http" && strings.EqualFold(os.Getenv("INTEGRATION_WEBHOOK_ALLOW_HTTP"), "true"))) {
		return nil, nil, invalid
	}
	if strings.EqualFold(os.Getenv("INTEGRATION_WEBHOOK_ALLOW_PRIVATE_ADDRESSES"), "true") {
		return u, nil, nil
	}
	addresses, err := net.DefaultResolver.LookupNetIP(ctx, "ip", u.Hostname())
	if err != nil || len(addresses) == 0 {
		return nil, nil, invalid
	}
	for _, ip := range addresses {
		if !integrations.PublicAddress(ip) {
			return nil, nil, invalid
		}
	}
	return u, addresses, nil
}

func ConfigureWatch(ctx context.Context, db *mongo.Database, c *api.IntegrationClientIdentity, body io.Reader) (bson.M, int) {
	var request struct {
		CallbackURL string   `json:"callbackUrl"`
		Events      []string `json:"events"`
		Enabled     *bool    `json:"enabled"`
	}
	if json.NewDecoder(body).Decode(&request) != nil {
		return nil, 400
	}
	filter := bson.M{"tokenId": c.TokenID, "clientId": c.ClientID, "ownerUserId": c.OwnerUserID}
	rows := db.Collection(webhookSubscriptions)
	now := util.ISO(time.Now())
	if request.Enabled != nil && !*request.Enabled {
		_, err := rows.UpdateOne(ctx, filter, bson.M{"$set": bson.M{"enabled": false, "updatedAtIso": now}})
		if err != nil {
			return nil, 503
		}
		return bson.M{"enabled": false, "callbackUrl": nil, "events": []string{}}, 200
	}
	events, ok := watchTypes(request.Events)
	if !ok {
		return nil, 400
	}
	target, _, err := watchURL(ctx, request.CallbackURL)
	if err != nil {
		return nil, 400
	}
	_, err = rows.UpdateOne(ctx, filter, bson.M{"$set": bson.M{"enabled": true, "callbackUrl": target.String(), "eventTypes": events, "updatedAtIso": now}, "$setOnInsert": bson.M{"_id": util.UUID(), "createdAtIso": now}}, options.UpdateOne().SetUpsert(true))
	if mongo.IsDuplicateKeyError(err) {
		return nil, 409
	}
	if err != nil {
		return nil, 503
	}
	return bson.M{"enabled": true, "callbackUrl": target.String(), "events": events}, 200
}

func SendWatch(ctx context.Context, db *mongo.Database, d *document.IntegrationWebhookDelivery) (int, error) {
	var subscription struct {
		Token string `bson:"tokenId"`
		URL   string `bson:"callbackUrl"`
	}
	err := db.Collection(webhookSubscriptions).FindOne(ctx, bson.M{"_id": d.SubscriptionID, "ownerUserId": d.OwnerUserID, "enabled": true}).Decode(&subscription)
	if err == mongo.ErrNoDocuments {
		return 0, nil
	}
	if err != nil {
		return 0, err
	}
	active, err := (integrations.Tokens{DB: db}).WebhookActive(ctx, d.OwnerUserID, subscription.Token)
	if err != nil || !active {
		return 0, err
	}
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	target, ips, err := watchURL(ctx, subscription.URL)
	if err != nil {
		return 0, err
	}
	tr := &http.Transport{DisableKeepAlives: true, DisableCompression: true}
	if len(ips) > 0 {
		tr.DialContext = func(ctx context.Context, network, addr string) (net.Conn, error) {
			_, port, err := net.SplitHostPort(addr)
			if err != nil {
				return nil, err
			}
			dialer := net.Dialer{}
			for _, ip := range ips {
				var conn net.Conn
				conn, err = dialer.DialContext(ctx, network, net.JoinHostPort(ip.String(), port))
				if err == nil {
					return conn, nil
				}
			}
			return nil, err
		}
	}
	client := http.Client{Transport: tr, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, target.String(), strings.NewReader(d.PayloadJson))
	if err != nil {
		return 0, err
	}
	req.Header.Set("Accept", "application/json")
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("User-Agent", "MyScoutee-Webhook/1.0.1")
	req.Header.Set("X-MyScoutee-Webhook-Id", string(d.ID))
	resp, err := client.Do(req)
	if err != nil {
		return 0, err
	}
	defer resp.Body.Close()
	_, err = io.Copy(io.Discard, resp.Body)
	return resp.StatusCode, err
}

func DisableTokenWebhooks(ctx context.Context, db *mongo.Database, id string) error {
	_, err := db.Collection(webhookSubscriptions).UpdateMany(ctx, bson.M{"tokenId": id}, bson.M{"$set": bson.M{"enabled": false, "updatedAtIso": util.ISO(time.Now())}})
	return err
}

type webhookAudience struct {
	db            *mongo.Database
	owner, name   string
	subscriptions []string
}

func activeSubscriptions(ctx context.Context, db *mongo.Database, owner, name string) (webhookAudience, error) {
	a := webhookAudience{db: db, owner: owner, name: name}
	type subscription struct {
		ID    string `bson:"_id"`
		Token string `bson:"tokenId"`
	}
	rows, err := store.Find[subscription](ctx, db.Collection(webhookSubscriptions), bson.M{"ownerUserId": owner, "enabled": true, "eventTypes": name}, options.Find().SetProjection(bson.M{"tokenId": 1}))
	if err != nil {
		return a, err
	}
	tokens := integrations.Tokens{DB: db}
	for _, sub := range rows {
		active, err := tokens.WebhookActive(ctx, owner, sub.Token)
		if err != nil {
			return a, err
		}
		if active {
			a.subscriptions = append(a.subscriptions, sub.ID)
		}
	}
	return a, nil
}

func (a webhookAudience) enqueue(ctx context.Context, kind, id string, resource bson.M, key *string, summary bool) error {
	if summary {
		hooks := integrations.Webhooks{DB: a.db, Product: true}
		if err := hooks.EnqueueEvents(ctx, a.owner, a.name, kind, id, resource, key); err != nil {
			return err
		}
	}
	deliveries := a.db.Collection(document.IntegrationWebhookDeliveryCollection)
	for _, sub := range a.subscriptions {
		var deliveryID string
		if key == nil {
			deliveryID = util.UUID()
		} else {
			deliveryID = util.NameUUID(a.name + ":" + sub + ":" + *key)
		}
		stamp := util.ISO(time.Now())
		payload, err := json.Marshal(bson.M{"deliveryId": deliveryID, "type": a.name, "occurredAt": stamp, "resource": resource})
		if err != nil {
			return err
		}
		row := document.IntegrationWebhookDelivery{ID: store.MongoID(deliveryID), SubscriptionID: sub, OwnerUserID: a.owner, EventType: a.name, ResourceType: kind, ResourceExternalID: id, PayloadJson: string(payload), Status: "PENDING", AttemptCount: new(int32), NextAttemptAtISO: stamp, CreatedAtISO: stamp}
		if _, err = deliveries.InsertOne(ctx, row); err != nil && (key == nil || !mongo.IsDuplicateKeyError(err)) {
			return err
		}
	}
	return nil
}

func enqueueEncounters(ctx context.Context, db *mongo.Database, owner, id string) error {
	a, err := activeSubscriptions(ctx, db, owner, integrations.EventEncounters)
	if err != nil {
		return err
	}
	if len(a.subscriptions) == 0 {
		has, err := repository.HasSubscription(ctx, db, owner, a.name, time.Now())
		if err != nil || !has {
			return err
		}
	}
	result, status := completedEncounters(ctx, db, owner, id, 0, math.MaxInt)
	if status != 200 {
		return fmt.Errorf("completed encounters unavailable (%d)", status)
	}
	pairs := result["pairs"].([]bson.M)
	for offset := 0; offset < max(1, len(pairs)); offset += 1000 {
		end := min(len(pairs), offset+1000)
		result["offset"], result["pairs"], result["nextOffset"] = offset, pairs[offset:end], nil
		if end < len(pairs) {
			result["nextOffset"] = end
		}
		key := fmt.Sprintf("%s:%d:%d", id, result["revision"], offset)
		if err := a.enqueue(ctx, "event", id, result, &key, offset == 0); err != nil {
			return err
		}
	}
	return nil
}
