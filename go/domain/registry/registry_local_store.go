package registry

import (
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"errors"
	"path/filepath"
	"regexp"
	"time"
	"unicode/utf8"

	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	"github.com/fssrepository/myscoutee-registry/registry/protocol"
	"github.com/fssrepository/myscoutee-server/go/domain/registry/config"
)

const stateLimit = 1048576

var (
	ErrState          = errors.New("invalid registry state or receipt")
	ErrMissingState   = errors.New("missing registry state")
	ErrTrust          = errors.New("registry fingerprint mismatch")
	ErrNode           = errors.New("invalid deployment identity")
	tokenPattern      = regexp.MustCompile("^[!-~]{8,128}$")
	deploymentPattern = regexp.MustCompile("^dep_[0-9a-f]{32}$")
	batchPattern      = regexp.MustCompile("^batch_[0-9a-f]{32}$")
	periodPattern     = regexp.MustCompile("^[0-9]{4}-(0[1-9]|1[0-2])$")
)

// The Java store wraps registration but stores the entire installation response.
type registrationState struct {
	Receipt registrationReceipt `json:"receipt"`
}
type localState struct {
	Schema             int                `json:"schema_version"`
	Version            string             `json:"protocol_version"`
	Scope              string             `json:"registry_scope"`
	Fingerprint        string             `json:"public_key_fingerprint"`
	RegistrationKey    string             `json:"registration_idempotency_key"`
	SoftwareVersion    string             `json:"registration_software_version"`
	InstallationKey    string             `json:"installation_idempotency_key"`
	Period             string             `json:"installation_period"`
	TrustedFingerprint string             `json:"trusted_registry_key_fingerprint,omitempty"`
	DeploymentID       string             `json:"deployment_id,omitempty"`
	Registration       *registrationState `json:"registration"`
	Installation       *batchReceipt      `json:"installation_batch"`
	UpdatedAt          string             `json:"updated_at"`
}

// Missing flags or counts must not be interpreted as false or zero.
type registrationReceipt struct{ protocol.RegistrationResponse }

func (r *registrationReceipt) UnmarshalJSON(data []byte) error {
	var v struct {
		protocol.RegistrationResponse
		Duplicate *bool `json:"duplicate"`
	}
	if json.Unmarshal(data, &v) != nil || v.Duplicate == nil {
		return ErrState
	}
	r.RegistrationResponse = v.RegistrationResponse
	r.Duplicate = *v.Duplicate
	return nil
}

type batchReceipt struct{ protocol.BatchResponse }

func (b *batchReceipt) UnmarshalJSON(data []byte) error {
	var v struct {
		protocol.BatchResponse
		Duplicate *bool `json:"duplicate"`
		Receipt   struct {
			protocol.MAUReceipt
			Count *int64 `json:"qualified_mau_count"`
		} `json:"receipt"`
	}
	if json.Unmarshal(data, &v) != nil || v.Duplicate == nil || v.Receipt.Count == nil {
		return ErrState
	}
	b.BatchResponse = v.BatchResponse
	b.Duplicate = *v.Duplicate
	b.Receipt = v.Receipt.MAUReceipt
	b.Receipt.QualifiedMAUCount = *v.Receipt.Count
	return nil
}

func randomToken(prefix string) string {
	var buf [24]byte
	rand.Read(buf[:])
	return prefix + base64.RawURLEncoding.EncodeToString(buf[:])
}
func (s *localState) validate() error {
	_, e := crypto.Canonical(false, s.SoftwareVersion)
	_, utc := crypto.UTCTimestamp(s.UpdatedAt)
	if s.Schema != 1 || s.Version != protocol.Version || !protocol.IsRegistryScope(s.Scope) || !crypto.ValidHash(s.Fingerprint) ||
		!tokenPattern.MatchString(s.RegistrationKey) || !tokenPattern.MatchString(s.InstallationKey) || !periodPattern.MatchString(s.Period) ||
		e != nil || utf8.RuneCountInString(s.SoftwareVersion) > 128 || utc != nil ||
		s.TrustedFingerprint != "" && !crypto.ValidHash(s.TrustedFingerprint) || s.DeploymentID != "" && !deploymentPattern.MatchString(s.DeploymentID) ||
		s.Registration != nil && (s.Registration.Receipt.DeploymentID != s.DeploymentID || s.Registration.Receipt.RegistryScope != s.Scope) ||
		s.Installation != nil && (s.Registration == nil || s.Installation.RegistryScope != s.Scope || s.Installation.Receipt.RegistryScope != s.Scope) {
		return ErrState
	}
	return nil
}

type localStore struct{ dir string }

func openStore(dir string) (localStore, error) {
	store := localStore{dir}
	if dir == "" || filepath.Clean(dir) == "." || filepath.Dir(dir) == dir {
		return store, ErrState
	}
	for _, path := range []string{dir, filepath.Join(dir, "receipts")} {
		if prepareParent(path) != nil {
			return store, ErrState
		}
		fd, err := directory(path)
		if err != nil {
			return store, ErrState
		}
		err = fd.Chmod(0700)
		fd.Close()
		if err != nil {
			return store, ErrState
		}
	}
	return store, nil
}
func readStored(file string, out any) (bool, error) {
	ok, err := regular(file)
	if err != nil {
		return false, ErrState
	}
	if !ok {
		return false, nil
	}
	data, err := readRegular(file, stateLimit)
	if err != nil || json.Unmarshal(data, out) != nil {
		return false, ErrState
	}
	return true, nil
}
func writeStored(file string, value any, replace bool) error {
	if _, err := regular(file); err != nil {
		return ErrState
	}
	data, err := json.Marshal(value)
	if err != nil || len(data) > stateLimit || writeAtomic(file, data, 0600, replace) != nil {
		return ErrState
	}
	return nil
}
func (store localStore) save(s *localState, replace bool) error {
	s.UpdatedAt = util.ISO(time.Now())
	if err := s.validate(); err != nil {
		return err
	}
	return writeStored(filepath.Join(store.dir, "deployment-state.json"), s, replace)
}
func (store localStore) load(c config.Registry, node *Signer, create bool) (*localState, error) {
	var s localState
	found, err := readStored(filepath.Join(store.dir, "deployment-state.json"), &s)
	if err != nil {
		return nil, err
	}
	if !found {
		if !create {
			return nil, ErrMissingState
		}
		s = localState{Schema: 1, Version: protocol.Version, Scope: c.Scope, Fingerprint: node.Fingerprint, RegistrationKey: randomToken("registration_"), SoftwareVersion: c.SoftwareVersion, InstallationKey: randomToken("installation_"), Period: time.Now().UTC().Format("2006-01")}
		// Persist both idempotency keys before contacting the registry.
		if err = store.save(&s, false); err != nil {
			return nil, err
		}
	} else if s.validate() != nil || s.Scope != c.Scope {
		return nil, ErrState
	}
	if s.Fingerprint != node.Fingerprint {
		return nil, ErrNode
	}
	return &s, nil
}
func (store localStore) installation(b *batchReceipt, existing bool) error {
	if !batchPattern.MatchString(b.BatchID) {
		return ErrState
	}
	path := filepath.Join(store.dir, "receipts", "installation-test-"+b.BatchID+".json")
	if existing {
		var saved batchReceipt
		ok, err := readStored(path, &saved)
		if err != nil || ok && saved != *b {
			return ErrState
		}
		if ok {
			return nil
		}
	}
	return writeStored(path, b, true)
}
