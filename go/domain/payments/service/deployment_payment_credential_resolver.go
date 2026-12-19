package service

import (
	"context"
	"net/http"
	"os"
	"strings"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/domain/platform/dto"
	platform "github.com/fssrepository/myscoutee-base/server/go/domain/platform/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

type paymentGateway struct {
	provider, endpoint, credential, publicURL, merchant string
}

var gatewayHTTP = &http.Client{Timeout: 20 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}

func resolveGateway(ctx context.Context, db *mongo.Database, demo bool, provider string, routing bool) (paymentGateway, int) {
	provider = strings.ToLower(strings.TrimSpace(provider))
	g := paymentGateway{provider: provider}
	switch provider {
	case "stripe":
		g.endpoint = "https://api.stripe.com"
	case "barion":
		g.endpoint = "https://api.barion.com"
	default:
		return paymentGateway{}, 400
	}
	prefix := "PAYMENT_" + strings.ToUpper(provider) + "_"
	if demo {
		if !demoSimulator(demo) || !strings.EqualFold(os.Getenv(prefix+"TEST_GATEWAY_ENABLED"), "true") {
			return paymentGateway{}, 503
		}
		g.endpoint = simulatorEndpoint(os.Getenv(prefix + "API_BASE_URL"))
		if g.endpoint == "" {
			return paymentGateway{}, 503
		}
		cfg, status := gatewayConfiguration(ctx)
		if status != 200 {
			return paymentGateway{}, status
		}
		if !cfg.Connected || !strings.EqualFold(strings.TrimSpace(cfg.Provider), provider) {
			return paymentGateway{}, 503
		}
		g.credential = strings.TrimSpace(cfg.Credential)
		if provider == "stripe" && !strings.HasPrefix(g.credential, "sk_test_") {
			return paymentGateway{}, 503
		}
		g.publicURL = strings.TrimRight(strings.TrimSpace(os.Getenv("PAYMENT_SIMULATOR_APPLICATION_BASE_URL")), "/")
		g.merchant = strings.TrimSpace(os.Getenv("PAYMENT_SIMULATOR_BARION_MERCHANT_ACCOUNT"))
	} else {
		var row struct {
			Payment struct {
				Provider   string               `bson:"providerId"`
				Credential *dto.EncryptedSecret `bson:"credentialEnvelope"`
				PublicURL  string               `bson:"publicBaseUrl"`
				Merchant   string               `bson:"merchantAccount"`
			} `bson:"payment"`
		}
		err := db.Collection("deploymentConfigurations").FindOne(ctx, bson.M{"_id": "deployment-configuration"}, options.FindOne().SetProjection(bson.M{"payment": 1})).Decode(&row)
		if err != nil && err != mongo.ErrNoDocuments {
			return paymentGateway{}, 503
		}
		p := row.Payment
		matches := strings.EqualFold(provider, strings.TrimSpace(p.Provider))
		if matches && p.Credential != nil {
			g.credential, err = (platform.DeploymentSecrets{}).Decrypt("payment-credential/"+provider, *p.Credential)
			if err != nil {
				return paymentGateway{}, 503
			}
		} else {
			g.credential = strings.TrimSpace(os.Getenv(prefix + "API_KEY"))
		}
		if matches {
			g.publicURL = strings.TrimSpace(p.PublicURL)
			g.merchant = strings.TrimSpace(p.Merchant)
		}
	}
	if g.credential == "" || routing && (g.publicURL == "" || provider == "barion" && g.merchant == "") {
		return paymentGateway{}, 503
	}
	return g, 200
}
