package registry

import (
	"crypto/ed25519"
	"encoding/base64"
	"errors"
	"net/url"
	"regexp"
	"strconv"
	"strings"

	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	"github.com/fssrepository/myscoutee-server/go/domain/registry/config"
)

var (
	ErrInput      = errors.New("invalid registry query")
	ErrProtocol   = errors.New("invalid registry response")
	groupPattern  = regexp.MustCompile("^opg_[0-9a-f]{32}$")
	numberPattern = regexp.MustCompile("^(0|[1-9][0-9]*)$")
)

type Network struct {
	*Client
	trustedDeployment
}

func OpenNetwork(c config.Registry, deployment string) (*Network, error) {
	if !crypto.ValidHash(c.ExpectedFingerprint) {
		return nil, ErrTrust
	}
	signer, err := LoadSigner(c)
	if err != nil {
		return nil, ErrNode
	}
	store, err := openStore(c.StateDir)
	if err != nil {
		return nil, err
	}
	state, err := store.load(c, signer, false)
	if err != nil {
		return nil, err
	}
	if state.Registration == nil || state.DeploymentID != deployment || state.TrustedFingerprint != c.ExpectedFingerprint {
		return nil, ErrState
	}
	key, _, err := state.verifyRegistration(c, state.Registration.Receipt)
	if err != nil {
		return nil, err
	}
	client, err := NewClient(c)
	if err != nil {
		return nil, err
	}
	return &Network{client, trustedDeployment{state, signer, key, store}}, nil
}

func (n *Network) keyID() string        { return n.state.Registration.Receipt.RegistryKeyID }
func (n *Network) DeploymentID() string { return n.state.DeploymentID }
func (n *Network) signed(msg []byte, signature string) bool {
	ok, err := crypto.VerifyBase64(n.key, msg, signature)
	return ok && err == nil
}

func rational(num, den string) bool {
	return numberPattern.MatchString(num) && numberPattern.MatchString(den) && den != "0"
}
func canonical(text string) bool { return text != "" && !strings.ContainsAny(text, "\r\n") }
func utc(stamp string) bool      { _, err := crypto.UTCTimestamp(stamp); return err == nil }
func queryLimit(limit *int32, max int32, params url.Values) error {
	if limit == nil {
		return nil
	}
	if *limit < 1 || *limit > max {
		return ErrInput
	}
	params.Set("limit", strconv.Itoa(int(*limit)))
	return nil
}

func decodeCursor(value string) ([]byte, []byte, error) {
	a, b, ok := strings.Cut(value, ".")
	if !ok || len(value) > 4096 || a == "" || b == "" {
		return nil, nil, ErrInput
	}
	enc := base64.RawURLEncoding.Strict()
	data, err := enc.DecodeString(a)
	sig, e := enc.DecodeString(b)
	if err != nil || e != nil || enc.EncodeToString(data) != a || enc.EncodeToString(sig) != b || len(sig) != ed25519.SignatureSize {
		return nil, nil, ErrInput
	}
	return data, sig, nil
}
