package service

import (
	"cmp"
	"context"
	"crypto/subtle"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	"maps"
	"strings"
	"time"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	tokens "github.com/fssrepository/myscoutee-base/server/go/domain/integrations/service"
	"github.com/fssrepository/myscoutee-registry/registry/protocol"
	"github.com/fssrepository/myscoutee-server/go/domain/registry"
	"github.com/fssrepository/myscoutee-server/go/domain/registry/config"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"
)

const settingsID = "deployment-registry"

type OperatorRegistry struct {
	DB     *mongo.Database
	Actor  string
	Config config.Registry
	Labels *localization.Cache
	Accept string
}
type RegistryRequest struct {
	BaseURL               string `json:"baseUrl"`
	ExpectedScope         string `json:"expectedScope"`
	InspectionToken       string `json:"inspectionToken"`
	RegistryBaseURL       string `json:"registryBaseUrl"`
	ExpectedRegistryScope string `json:"expectedRegistryScope"`
}

func EnsureRegistryIndexes(ctx context.Context, db *mongo.Database) error {
	_, err := db.Collection("operatorRegistryEndpoints").Indexes().CreateMany(ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "enabled", Value: 1}, {Key: "sortOrder", Value: 1}, {Key: "label", Value: 1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("operator_registry_endpoint_enabled_sort")},
		{Keys: bson.D{{Key: "baseUrl", Value: 1}, {Key: "registryScope", Value: 1}}, Options: options.Index().SetName("operator_registry_endpoint_base_scope").SetUnique(true)},
	})
	if err != nil {
		return err
	}
	return ensureReportIndexes(ctx, db)
}

func (s OperatorRegistry) load(ctx context.Context) (bson.M, int) {
	row, err := store.One[bson.M](s.DB.Collection("operatorRegistrySettings").FindOne(ctx, bson.M{"_id": settingsID}))
	if err != nil {
		return nil, 503
	}
	if row == nil {
		return bson.M{"_id": settingsID, "schemaVersion": 2, "lifecycle": "UNCONFIGURED", "enabled": false}, 200
	}
	return *row, 200
}

func nested(d bson.M, key string) bson.M { value, _ := d[key].(bson.M); return value }
func fields(row bson.M, keys ...string) bson.M {
	m := bson.M{}
	for _, key := range keys {
		m[key] = row[key]
	}
	return m
}
func (s OperatorRegistry) save(ctx context.Context, r bson.M, now time.Time) int {
	audit := nested(r, "audit")
	if audit == nil {
		audit = bson.M{}
		r["audit"] = audit
	}
	if mapper.Text(audit, "createdAt") == "" {
		audit["createdAt"] = util.ISO(now)
	}
	audit["updatedAt"], audit["updatedBy"] = util.ISO(now), s.Actor
	r["schemaVersion"] = 2
	coll := s.DB.Collection("operatorRegistrySettings")
	var err error
	if version := r["version"]; version == nil {
		r["version"] = int64(0)
		_, err = coll.InsertOne(ctx, r)
	} else {
		var v int64
		switch x := version.(type) {
		case int32:
			v = int64(x)
		case int64:
			v = x
		default:
			return 409
		}
		r["version"] = v + 1
		var result *mongo.UpdateResult
		result, err = coll.ReplaceOne(ctx, bson.M{"_id": settingsID, "version": v}, r)
		if err == nil && result.MatchedCount != 1 {
			return 409
		}
	}
	if mongo.IsDuplicateKeyError(err) {
		return 409
	}
	if err != nil {
		return 503
	}
	return 200
}

func (s OperatorRegistry) target(raw, scope string) (string, string, int) {
	raw, scope = strings.TrimSpace(raw), strings.TrimSpace(scope)
	if s.Config.Demo {
		if s.Config.BaseURL != "" {
			configured, err := registry.Origin(s.Config.BaseURL)
			if err != nil {
				return "", "", 400
			}
			if raw != "" {
				v, e := registry.Origin(raw)
				if e != nil || v != configured {
					return "", "", 400
				}
			}
			raw = configured
		}
		if expected := s.Config.Scope; expected != "" {
			if !protocol.IsRegistryScope(expected) {
				return "", "", 503
			}
			if scope != "" && scope != expected {
				return "", "", 400
			}
			scope = expected
		}
	}
	base, err := registry.Origin(raw)
	if err != nil || !s.Config.Demo && !strings.HasPrefix(strings.ToLower(base), "https://") || scope != "" && !protocol.IsRegistryScope(scope) {
		return "", "", 400
	}
	return base, scope, 200
}

func (s OperatorRegistry) runtime(base, scope, fingerprint string, confirmed bool) config.Registry {
	c := s.Config
	c.BaseURL, c.Scope, c.ExpectedFingerprint = base, scope, fingerprint
	c.Enabled, c.Confirmed, c.TrustOnFirstUse = true, confirmed, false
	if !c.Demo {
		c.AllowHTTP = false
		c.HTTPHosts = ""
	}
	return c
}

func (s OperatorRegistry) inspectLive(ctx context.Context, base, scope, fingerprint string) (bson.M, int) {
	client, err := registry.NewClient(s.runtime(base, scope, fingerprint, false))
	if err != nil {
		return nil, 502
	}
	defer client.Close()
	v, err := client.Inspect(ctx)
	if err != nil {
		return nil, 502
	}
	return bson.M{"baseUrl": base, "registryScope": v.Scope, "protocolVersion": v.Version, "registryKeyId": v.KeyID, "registryPublicKeyFingerprint": v.Fingerprint, "identityEndpoint": v.Endpoint}, 200
}

func sameRegistry(a, b bson.M) bool {
	for _, key := range []string{"baseUrl", "registryScope", "registryKeyId", "registryPublicKeyFingerprint"} {
		if mapper.Text(a, key) == "" || a[key] != b[key] {
			return false
		}
	}
	return true
}
func compatible(r, next bson.M) bool {
	prior := nested(r, "selection")
	return prior == nil || r["registrationRequest"] == nil && r["enrollment"] == nil || sameRegistry(prior, next)
}
func registryIdentity(row bson.M) bson.M {
	return fields(row, "identityEndpoint", "protocolVersion", "registryScope")
}

func (s OperatorRegistry) Inspect(ctx context.Context, q RegistryRequest) (bson.M, int) {
	base, scope, status := s.target(q.BaseURL, q.ExpectedScope)
	if status != 200 {
		return nil, status
	}
	draft, status := s.inspectLive(ctx, base, scope, "")
	if status != 200 {
		return nil, status
	}
	r, status := s.load(ctx)
	if status != 200 {
		return nil, status
	}
	now, token := time.Now(), tokens.RandomValue("inspection_")
	draft["tokenHash"] = crypto.SHA256([]byte(token))
	draft["inspectedAt"], draft["inspectedBy"], draft["expiresAt"] = util.ISO(now), s.Actor, util.ISO(now.Add(30*time.Minute))
	r["draftInspection"] = draft
	if r["selection"] == nil {
		r["lifecycle"] = "INSPECTED"
	}
	if code := s.save(ctx, r, now); code != 200 {
		return nil, code
	}
	return bson.M{"inspectionToken": token, "expiresAt": draft["expiresAt"], "baseUrl": base, "simulation": false, "registryIdentity": registryIdentity(draft)}, 200
}

func (s OperatorRegistry) selectRegistry(r, next bson.M, now time.Time) {
	selected := maps.Clone(next)
	selected["confirmedAt"], selected["confirmedBy"] = util.ISO(now), s.Actor
	r["selection"], r["lifecycle"], r["enabled"] = selected, "CONFIGURED", true
	delete(r, "draftInspection")
	delete(r, "registrationRequest")
	delete(r, "lastError")
}

func (s OperatorRegistry) Confirm(ctx context.Context, q RegistryRequest) (bson.M, int) {
	r, status := s.load(ctx)
	if status != 200 {
		return nil, status
	}
	d := nested(r, "draftInspection")
	token := strings.TrimSpace(q.InspectionToken)
	expires := util.ParseExactInstant(mapper.Text(d, "expiresAt"))
	if token == "" || subtle.ConstantTimeCompare([]byte(crypto.SHA256([]byte(token))), []byte(mapper.Text(d, "tokenHash"))) != 1 || expires == nil || !expires.After(time.Now()) {
		return nil, 409
	}
	base, scope, code := s.target(mapper.Text(d, "baseUrl"), mapper.Text(d, "registryScope"))
	if code != 200 {
		return nil, 502
	}
	fresh, code := s.inspectLive(ctx, base, scope, mapper.Text(d, "registryPublicKeyFingerprint"))
	if code != 200 {
		return nil, code
	}
	if !sameRegistry(d, fresh) || fresh["protocolVersion"] != d["protocolVersion"] || !compatible(r, fresh) {
		return nil, 409
	}
	now := time.Now()
	s.selectRegistry(r, fresh, now)
	if code = s.save(ctx, r, now); code != 200 {
		return nil, code
	}
	return s.status(ctx, r)
}

func (s OperatorRegistry) Status(ctx context.Context) (bson.M, int) {
	r, code := s.load(ctx)
	if code != 200 {
		return nil, code
	}
	return s.status(ctx, r)
}
func (s OperatorRegistry) status(ctx context.Context, r bson.M) (bson.M, int) {
	endpoints, err := store.Find[bson.M](ctx, s.DB.Collection("operatorRegistryEndpoints"), bson.M{"enabled": true}, options.Find().SetSort(bson.D{{Key: "sortOrder", Value: 1}, {Key: "label", Value: 1}, {Key: "_id", Value: 1}}))
	if err != nil {
		return nil, 503
	}
	selected := nested(r, "selection")
	list := []bson.M{}
	defaults := bson.M{"baseUrl": nil, "registryScope": nil}
	for i, e := range endpoints {
		item := fields(e, "baseUrl", "label", "registryScope")
		item["id"] = e["_id"]
		item["selected"] = selected != nil && selected["baseUrl"] == e["baseUrl"] && selected["registryScope"] == e["registryScope"]
		if i == 0 {
			defaults = fields(e, "baseUrl", "registryScope")
		}
		list = append(list, item)
	}
	mode := "REAL"
	if s.Config.Demo {
		mode = "DEMO"
	}
	state, _ := registry.InspectNode(s.Config)
	response := bson.M{"mode": mode, "lifecycle": cmp.Or(mapper.Text(r, "lifecycle"), "UNCONFIGURED"), "enabled": r["enabled"] == true, "simulation": false, "registryOptions": list, "candidateDefaults": defaults, "nodeIdentity": bson.M{"state": state, "initializedAt": nested(r, "nodeIdentity")["initializedAt"]}, "audit": fields(nested(r, "audit"), "createdAt", "updatedAt", "lastAttemptAt", "lastSuccessAt", "disabledAt", "updatedBy"), "draftInspection": nil, "selection": nil, "enrollment": nil, "lastError": nil}
	if draft := nested(r, "draftInspection"); draft != nil {
		response["draftInspection"] = fields(draft, "baseUrl", "registryScope", "inspectedAt", "expiresAt")
	}
	if selected != nil {
		response["selection"] = bson.M{"baseUrl": selected["baseUrl"], "registryIdentity": registryIdentity(selected), "confirmedAt": selected["confirmedAt"]}
	}
	if enrollment := nested(r, "enrollment"); enrollment != nil {
		response["enrollment"] = fields(enrollment, "deploymentCode", "installationTestBatchId", "installationTestAcceptedAt", "installationTestLedgerIndex", "completedAt")
	}
	if problem := nested(r, "lastError"); problem != nil {
		visible := fields(problem, "code", "message", "at", "retryable")
		if value := s.Labels.RequestMessage(s.Accept, errorLabel(mapper.Text(problem, "code"))); value != nil {
			visible["message"] = *value
		}
		response["lastError"] = visible
	}
	return response, 200
}

func errorLabel(code string) string {
	return "operator.registry.error." + strings.ReplaceAll(strings.ToLower(code), "_", ".")
}

func (s OperatorRegistry) fail(ctx context.Context, row bson.M, code string) (*registry.Enrollment, int) {
	now := time.Now()
	msg, _ := s.Labels.Message("en", errorLabel(code))
	row["lifecycle"] = "ERROR"
	row["lastError"] = bson.M{"code": code, "message": msg, "at": util.ISO(now), "retryable": code == "REGISTRY_UNAVAILABLE"}
	return nil, s.save(ctx, row, now)
}

func (s OperatorRegistry) synchronize(ctx context.Context, row bson.M) (*registry.Enrollment, int) {
	selected := nested(row, "selection")
	c := s.runtime(mapper.Text(selected, "baseUrl"), mapper.Text(selected, "registryScope"), mapper.Text(selected, "registryPublicKeyFingerprint"), true)
	now := time.Now()
	audit := nested(row, "audit")
	if audit == nil {
		audit = bson.M{}
		row["audit"] = audit
	}
	audit["lastAttemptAt"] = util.ISO(now)
	row["lifecycle"] = "REGISTERING"
	delete(row, "lastError")
	if code := s.save(ctx, row, now); code != 200 {
		return nil, code
	}
	state, node := registry.ObserveNode(c)
	switch state {
	case "INCOMPLETE":
		return s.fail(ctx, row, "NODE_IDENTITY_INCOMPLETE")
	case "MISSING":
		if row["nodeIdentity"] != nil || row["enrollment"] != nil {
			return s.fail(ctx, row, "NODE_IDENTITY_MISSING")
		}
		var err error
		node, err = registry.InitializeNode(c)
		if err != nil {
			return s.fail(ctx, row, "NODE_IDENTITY_INVALID")
		}
	}
	if fp := mapper.Text(nested(row, "nodeIdentity"), "publicKeyFingerprint"); fp != "" && node.Fingerprint != fp {
		return s.fail(ctx, row, "NODE_IDENTITY_CHANGED")
	}
	if row["nodeIdentity"] == nil {
		at := time.Now()
		row["nodeIdentity"] = bson.M{"state": "READY", "publicKeyFingerprint": node.Fingerprint, "initializedAt": util.ISO(at)}
		if code := s.save(ctx, row, at); code != 200 {
			return nil, code
		}
	}
	client, err := registry.NewClient(c)
	if err != nil {
		return s.fail(ctx, row, "REGISTRY_UNAVAILABLE")
	}
	defer client.Close()
	out, err := client.Enroll(ctx, node, row["enrollment"] == nil)
	if err != nil {
		code := "REGISTRY_UNAVAILABLE"
		switch err {
		case registry.ErrMissingState:
			code = "LOCAL_STATE_MISSING"
		case registry.ErrState:
			code = "LOCAL_STATE_INVALID"
		case registry.ErrTrust:
			code = "REGISTRY_IDENTITY_CHANGED"
		case registry.ErrNode:
			code = "NODE_IDENTITY_INVALID"
		}
		return s.fail(ctx, row, code)
	}
	at := time.Now()
	row["enrollment"] = bson.M{"deploymentCode": out.DeploymentID, "installationTestBatchId": out.BatchID, "installationTestAcceptedAt": out.AcceptedAt, "installationTestLedgerIndex": out.LedgerIndex, "completedAt": util.ISO(at)}
	row["lifecycle"], row["enabled"] = "REGISTERED", true
	audit["lastSuccessAt"] = util.ISO(at)
	return out, s.save(ctx, row, at)
}

func (s OperatorRegistry) Register(ctx context.Context, q RegistryRequest) (bson.M, int) {
	if strings.TrimSpace(q.RegistryBaseURL) == "" || strings.TrimSpace(q.ExpectedRegistryScope) == "" {
		return nil, 400
	}
	base, scope, code := s.target(q.RegistryBaseURL, q.ExpectedRegistryScope)
	if code != 200 {
		return nil, code
	}
	fresh, code := s.inspectLive(ctx, base, scope, "")
	if code != 200 {
		return nil, code
	}
	row, code := s.load(ctx)
	if code != 200 {
		return nil, code
	}
	if !compatible(row, fresh) {
		return nil, 409
	}
	now := time.Now()
	s.selectRegistry(row, fresh, now)
	request := fields(fresh, "baseUrl", "registryScope", "registryKeyId", "registryPublicKeyFingerprint")
	request["requestedAt"], request["requestedBy"] = util.ISO(now), s.Actor
	row["registrationRequest"] = request
	out, code := s.synchronize(ctx, row)
	if code != 200 {
		return nil, code
	}
	status, code := s.status(ctx, row)
	if code != 200 {
		return nil, code
	}
	var entry bson.M
	upserts := []bson.M{}
	delta := 0
	if out != nil {
		entry = bson.M{"rowId": out.DeploymentID, "view": "unclaimed", "groupId": "", "label": out.DeploymentID, "avatarUrl": "", "claimState": "unclaimed", "eligibilityStatus": "inactive", "deploymentCount": 1, "weightNumerator": "0", "weightDenominator": "1", "shareNumerator": "0", "shareDenominator": "1"}
		upserts = append(upserts, entry)
		if !out.Duplicate {
			delta = 1
		}
	}
	return bson.M{"status": status, "leaderboardEntry": entry, "leaderboardUpserts": upserts, "removedLeaderboardEntryIds": []string{}, "leaderboardTotalDelta": delta, "created": delta == 1}, 200
}

func (s OperatorRegistry) Retry(ctx context.Context) (bson.M, int) {
	row, code := s.load(ctx)
	if code != 200 {
		return nil, code
	}
	selected := nested(row, "selection")
	if row["enabled"] != true || selected == nil {
		return nil, 409
	}
	if row["lifecycle"] == "REGISTERED" {
		return s.status(ctx, row)
	}
	if row["lifecycle"] != "ERROR" && row["lifecycle"] != "REGISTERING" || !sameRegistry(selected, nested(row, "registrationRequest")) {
		return nil, 409
	}
	if _, code = s.synchronize(ctx, row); code != 200 {
		return nil, code
	}
	return s.status(ctx, row)
}

func (s OperatorRegistry) Disconnect(ctx context.Context) (bson.M, int) {
	row, code := s.load(ctx)
	if code != 200 {
		return nil, code
	}
	now := time.Now()
	var archive *registry.BindingArchive
	var entry bson.M
	upserts := []bson.M{}
	removed := []string{}
	id := mapper.Text(nested(row, "enrollment"), "deploymentCode")
	if id != "" && nested(row, "selection") != nil {
		n, code := s.networkFor(row, true)
		if code != 200 {
			return nil, 502
		}
		defer n.Close()
		prior, err := n.ClaimStatus(ctx)
		if err != nil {
			return nil, 502
		}
		out, err := n.Apply(ctx, protocol.OperatorActionRequest{Action: protocol.OperatorActionDeactivateDeployment})
		if err != nil {
			return nil, 502
		}
		receipt := out.Receipt
		if receipt.SubjectDeploymentID != id || prior.Claimed && (receipt.ClaimState != "withdrawn" || receipt.GroupID == "") ||
			prior.Group != "" && receipt.GroupID != "" && prior.Group != receipt.GroupID {
			return nil, 502
		}
		if group := cmp.Or(receipt.GroupID, prior.Group); group != "" {
			current, _, err := n.ClaimedRows(ctx, group, "")
			if err != nil {
				return nil, 502
			}
			if current == nil {
				removed = append(removed, group)
			} else {
				entry = leaderboardRow(*current)
				upserts = append(upserts, entry)
			}
		}
		removed = append(removed, id)
		archive, err = n.Archive(receipt, util.ISO(now), s.Actor)
		if err != nil {
			return nil, 500
		}
		// A closed HTTP request must not interrupt the MongoDB update after archival.
		var cancel context.CancelFunc
		ctx, cancel = context.WithTimeout(context.WithoutCancel(ctx), s.Config.RequestTimeout)
		defer cancel()
	} else if row["enrollment"] != nil || row["registrationRequest"] != nil || row["lifecycle"] == "REGISTERED" || row["lifecycle"] == "REGISTERING" || row["lifecycle"] == "ERROR" {
		return nil, 409
	}
	row["enabled"], row["lifecycle"] = false, "UNCONFIGURED"
	for _, key := range []string{"draftInspection", "selection", "registrationRequest", "enrollment", "lastError"} {
		delete(row, key)
	}
	audit := nested(row, "audit")
	if audit == nil {
		audit = bson.M{}
		row["audit"] = audit
	}
	audit["disabledAt"], audit["disabledBy"] = util.ISO(now), s.Actor
	if code = s.save(ctx, row, now); code != 200 {
		if archive != nil && archive.Restore() != nil {
			return nil, 500
		}
		return nil, code
	}
	if archive != nil {
		if _, err := s.DB.Collection(claimCollection).DeleteOne(ctx, bson.M{"_id": claimID}); err != nil {
			return nil, 503
		}
	}
	delta := 0
	if entry == nil && len(removed) > 0 {
		delta = -1
	}
	status, code := s.status(ctx, row)
	if code != 200 {
		return nil, code
	}
	return bson.M{"status": status, "leaderboardEntry": entry, "leaderboardUpserts": upserts, "removedLeaderboardEntryIds": removed, "leaderboardTotalDelta": delta, "created": false}, 200
}
