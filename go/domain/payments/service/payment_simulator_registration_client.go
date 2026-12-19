package service

import (
	"bytes"
	"context"
	"crypto/subtle"
	"encoding/json"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
	"io"
	"net/http"
	"net/url"
	"os"
	"strings"
	"time"
)

var simulator = &http.Client{Timeout: 5 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}

func DemoProvider(ctx context.Context) (any, int) {
	return demoProvider(ctx, false)
}
func demoProvider(ctx context.Context, checkout bool) (any, int) {
	if !strings.EqualFold(os.Getenv("PAYMENT_SIMULATOR_ENABLED"), "true") {
		return nil, 200
	}
	gateway, status := gatewayConfiguration(ctx)
	if status != 200 {
		return nil, status
	}
	id := strings.ToLower(strings.TrimSpace(gateway.Provider))
	if id == "" {
		return nil, 502
	}
	if checkout && id != "none" && !gateway.Connected {
		return nil, 503
	}
	if !gateway.Connected || id == "none" {
		return nil, 200
	}
	return id, 200
}

type gatewayConfig struct {
	Provider   string
	Connected  bool
	Credential string
}

func gatewayConfiguration(ctx context.Context) (gatewayConfig, int) {
	var cfg gatewayConfig
	status := simulatorRequest(ctx, http.MethodGet, []string{"configuration"}, nil, &cfg)
	return cfg, status
}

func simulatorRequest(ctx context.Context, method string, path []string, body, responseBody any) int {
	if !strings.EqualFold(os.Getenv("PAYMENT_SIMULATOR_ENABLED"), "true") {
		return 503
	}
	key := os.Getenv("PAYMENT_SIMULATOR_API_KEY")
	base := simulatorEndpoint(os.Getenv("PAYMENT_SIMULATOR_BASE_URL"))
	if base == "" || !strings.HasPrefix(key, "sk_test_") || os.Getenv("PAYMENT_SIMULATOR_REGISTRATION_CALLBACK_URL") == "" {
		return 503
	}

	target := base + "/myscoutee/v1"
	for _, s := range path {
		if s == "" || s == "." || s == ".." {
			return 400
		}
		target += "/" + url.PathEscape(s)
	}
	var reader io.Reader
	if body != nil {
		raw, err := json.Marshal(body)
		if err != nil {
			return 400
		}
		reader = bytes.NewReader(raw)
	}
	req, err := http.NewRequestWithContext(ctx, method, target, reader)
	if err != nil {
		return 503
	}
	req.Header.Set("Authorization", "Bearer "+key)
	req.Header.Set("Content-Type", "application/json")
	response, err := simulator.Do(req)
	if err != nil {
		return 502
	}
	defer response.Body.Close()

	if response.StatusCode < 200 || response.StatusCode >= 300 {
		return 502
	}
	if responseBody != nil {
		raw, err := io.ReadAll(io.LimitReader(response.Body, 65537))
		if err != nil || len(raw) > 65536 || json.Unmarshal(raw, responseBody) != nil {
			return 502
		}
	}
	return 200
}
func SimulatorCallbackAuthorized(header string) bool {
	key := os.Getenv("PAYMENT_SIMULATOR_API_KEY")
	supplied := strings.TrimSpace(strings.TrimPrefix(strings.TrimSpace(header), "Bearer "))
	return strings.EqualFold(os.Getenv("PAYMENT_SIMULATOR_ENABLED"), "true") && strings.HasPrefix(key, "sk_test_") && subtle.ConstantTimeCompare([]byte(key), []byte(supplied)) == 1
}

type gatewayRegistration struct {
	ID, Provider, Status, URL, ProviderToken, Brand, Last4, CardholderName, ExpiresAt string
	ExpiryMonth, ExpiryYear                                                           int
}

func simulatorRegistration(ctx context.Context, id string, body any) (gatewayRegistration, int) {
	var gateway gatewayRegistration
	method, path := http.MethodGet, []string{"payment-method-registrations"}
	if body == nil {
		path = append(path, id)
	} else {
		method = http.MethodPost
	}
	status := simulatorRequest(ctx, method, path, body, &gateway)
	if status == 200 && strings.TrimSpace(gateway.ID) == "" {
		status = 502
	}
	return gateway, status
}

type GatewayConfigurationAccess struct {
	URL       string `json:"url"`
	ExpiresAt string `json:"expiresAt"`
}

func SimulatorAccess(ctx context.Context, db *mongo.Database, group *string, authorization bool) (GatewayConfigurationAccess, int) {
	var access GatewayConfigurationAccess
	path := "configuration-access"
	body := bson.M{}
	if authorization {
		path = "authorization-access"
		base := "dating"
		if group != nil {
			base = *group
		}
		users, err := store.Find[bson.M](ctx, db.Collection("users"), bson.M{"workspaceGroupId": group}, options.Find().SetProjection(bson.M{"userId": 1}))
		if err != nil {
			return access, 503
		}
		ids := make([]string, 0, len(users))
		for _, u := range users {
			if id := text(u, "userId"); id != "" {
				ids = append(ids, id)
			}
		}
		payments, err := store.Find[bson.M](ctx, db.Collection("payments"), bson.M{"userId": bson.M{"$in": ids}}, options.Find().SetProjection(bson.M{"checkoutSessionId": 1}))
		if err != nil {
			return access, 503
		}
		refs := []string{}
		for _, p := range payments {
			if session := text(p, "checkoutSessionId"); session != "" {
				refs = append(refs, "myscoutee:"+session)
			}
		}
		body = bson.M{"baseGroupId": base, "userReferences": ids, "paymentReferences": util.DistinctIDs(refs)}
	}
	status := simulatorRequest(ctx, http.MethodPost, []string{path}, body, &access)
	if status == 200 && (strings.TrimSpace(access.URL) == "" || strings.TrimSpace(access.ExpiresAt) == "") {
		return GatewayConfigurationAccess{}, 502
	}
	return access, status
}
