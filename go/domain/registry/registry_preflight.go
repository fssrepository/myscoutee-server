package registry

import (
	"context"
	"errors"
	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	"github.com/fssrepository/myscoutee-registry/registry/protocol"
)

type Inspection struct {
	Endpoint, Version, Scope, KeyID, Fingerprint, PublicKey string
}

func (c *Client) Inspect(ctx context.Context) (*Inspection, error) {
	var identity protocol.RegistryIdentity
	if err := c.request(ctx, protocol.IdentityPath, nil, &identity); err != nil {
		return nil, err
	}
	return verifyIdentity(c.Config.BaseURL+protocol.IdentityPath, c.Config.Scope, c.Config.ExpectedFingerprint, identity)
}

func verifyIdentity(endpoint, scope, fingerprint string, v protocol.RegistryIdentity) (*Inspection, error) {
	if v.ProtocolVersion != protocol.Version || !protocol.IsRegistryScope(v.RegistryScope) || scope != "" && v.RegistryScope != scope {
		return nil, errors.New("unexpected registry protocol or scope")
	}
	key, der, err := protocol.ParsePublicKey(v.RegistryPublicKey)
	if err != nil {
		return nil, err
	}
	actual := protocol.PublicKeyFingerprint(der)
	if v.RegistryKeyID != protocol.RegistryKeyID(der) || fingerprint != "" && fingerprint != actual {
		return nil, errors.New("unexpected registry key")
	}
	msg := protocol.RegistryIdentityMessage(v.ProtocolVersion, v.RegistryScope, v.RegistryKeyID, v.RegistryPublicKey)
	if ok, err := crypto.VerifyBase64(key, msg, v.Signature); err != nil || !ok {
		return nil, errors.New("invalid registry identity signature")
	}
	return &Inspection{endpoint, v.ProtocolVersion, v.RegistryScope, v.RegistryKeyID, actual, v.RegistryPublicKey}, nil
}
