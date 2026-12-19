package registry

import (
	"context"
	"encoding/base64"
	"strings"
	"unicode/utf16"

	"github.com/cloudflare/circl/oprf"
	"github.com/cloudflare/circl/zk/dleq"
	"golang.org/x/text/cases"
	"golang.org/x/text/language"
	"golang.org/x/text/unicode/norm"

	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
)

// Use the same RFC 9497 suite and proof verifier as the registry.
type IdentityKey struct {
	Version int64
	encoded string
	client  oprf.VerifiableClient
}

func (n *Network) CurrentIdentityKey(ctx context.Context) (*IdentityKey, error) {
	var key p.GlobalIdentityVOPRFKey
	if err := n.request(ctx, p.GlobalIdentityVOPRFKeyPath, nil, &key); err != nil {
		return nil, err
	}
	if key.ProtocolVersion != p.Version || key.RegistryScope != n.Scope() || key.KeyVersion <= 0 || key.Suite != p.GlobalIdentityVOPRFSuite || key.Mode != p.GlobalIdentityVOPRFMode || key.Status != p.GlobalIdentityKeyActive ||
		key.RegistryKeyID != n.keyID() || key.RegistryPublicKey != n.state.Registration.Receipt.RegistryPublicKey || !utc(key.ActivatedAt) || !n.signed(p.GlobalIdentityVOPRFKeyMessage(key), key.Signature) {
		return nil, ErrProtocol
	}
	raw, err := crypto.StandardBase64(key.PublicKey)
	var pk oprf.PublicKey
	if err != nil || len(raw) != 33 || pk.UnmarshalBinary(oprf.SuiteP256, raw) != nil {
		return nil, ErrProtocol
	}
	return &IdentityKey{key.KeyVersion, key.PublicKey, oprf.NewVerifiableClient(oprf.SuiteP256, &pk)}, nil
}

func NormalizeEmail(email string) (string, error) {
	normalized := cases.Lower(language.Und).String(strings.TrimSpace(norm.NFC.String(email)))
	if strings.IndexByte(normalized, '@') <= 0 || strings.HasSuffix(normalized, "@") || strings.ContainsAny(normalized, "\r\n") || len(utf16.Encode([]rune(normalized))) > 320 {
		return "", ErrInput
	}
	return normalized, nil
}

func (n *Network) EvaluateIdentity(ctx context.Context, key *IdentityKey, normalizedEmail string) (string, error) {
	input, err := crypto.Canonical(false, "myscoutee-global-identity-email-v1", normalizedEmail)
	if err != nil {
		return "", err
	}
	defer clear(input)
	finish, req, err := key.client.Blind([][]byte{input})
	if err != nil {
		return "", ErrProtocol
	}
	element, err := req.Elements[0].MarshalBinaryCompress()
	if err != nil {
		return "", ErrProtocol
	}
	q := p.GlobalIdentityEvaluationRequest{ProtocolVersion: p.Version, RegistryScope: n.Scope(), DeploymentID: n.DeploymentID(), IdempotencyKey: randomToken("gieval_"), KeyVersion: key.Version, Suite: p.GlobalIdentityVOPRFSuite, BlindedElement: base64.StdEncoding.EncodeToString(element)}
	q.PayloadHash = p.Digest(p.GlobalIdentityEvaluationPayload(q.KeyVersion, q.Suite, q.BlindedElement))
	q.Timestamp, q.Nonce, q.Signature = n.signer.signedRequest(p.GlobalIdentityEvaluatePath, n.Scope(), n.DeploymentID(), q.IdempotencyKey, q.PayloadHash)
	requestHash := p.Digest(p.CanonicalRequest("POST", p.GlobalIdentityEvaluatePath, p.Version, n.Scope(), n.DeploymentID(), q.Timestamp, q.Nonce, q.IdempotencyKey, q.PayloadHash))
	var response struct {
		p.GlobalIdentityEvaluationResponse
		Duplicate *bool `json:"duplicate"`
	}
	if err := n.request(ctx, p.GlobalIdentityEvaluatePath, q, &response); err != nil {
		return "", err
	}
	r := response.GlobalIdentityEvaluationResponse
	if response.Duplicate == nil || r.ProtocolVersion != p.Version || r.RegistryScope != n.Scope() || r.DeploymentID != n.DeploymentID() || r.KeyVersion != key.Version || r.Suite != q.Suite || r.PublicKey != key.encoded ||
		r.RequestHash != requestHash || r.RegistryKeyID != n.keyID() || r.RegistryPublicKey != n.state.Registration.Receipt.RegistryPublicKey || !utc(r.EvaluatedAt) ||
		r.ResponseHash != p.Digest(p.GlobalIdentityEvaluationResult(r.KeyVersion, r.Suite, r.PublicKey, r.EvaluatedElement, r.Proof)) ||
		!n.signed(p.GlobalIdentityEvaluationReceiptMessage(p.Version, n.Scope(), n.DeploymentID(), r.KeyVersion, r.Suite, requestHash, r.ResponseHash, r.EvaluatedAt, r.RegistryKeyID), r.ReceiptSignature) {
		return "", ErrProtocol
	}
	group := oprf.SuiteP256.Group()
	raw, err := crypto.StandardBase64(r.EvaluatedElement)
	evaluated := group.NewElement()
	if err != nil || len(raw) != 33 || evaluated.UnmarshalBinary(raw) != nil || evaluated.IsIdentity() {
		return "", ErrProtocol
	}
	proof, err := crypto.StandardBase64(r.Proof)
	var verified dleq.Proof
	if err != nil || len(proof) != 64 || verified.UnmarshalBinary(group, proof) != nil {
		return "", ErrProtocol
	}
	output, err := key.client.Finalize(finish, &oprf.Evaluation{Elements: []oprf.Evaluated{evaluated}, Proof: &verified})
	if err != nil || len(output) != 1 || len(output[0]) != 32 {
		return "", ErrProtocol
	}
	defer clear(output[0])
	message := p.NetworkIdentityCommitmentMessage(key.Version, q.Suite, base64.StdEncoding.EncodeToString(output[0]))
	defer clear(message)
	return p.Digest(message), nil
}
