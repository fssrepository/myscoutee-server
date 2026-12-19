package registry

import (
	"bytes"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/x509"
	"encoding/base64"
	"encoding/pem"
	"errors"
	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	"github.com/fssrepository/myscoutee-server/go/domain/registry/config"
	"io"
	"os"
	"path/filepath"
	"syscall"
)

type Signer struct {
	key                    ed25519.PrivateKey
	PublicKey, Fingerprint string
}

func (s *Signer) Sign(msg []byte) string {
	return base64.StdEncoding.EncodeToString(ed25519.Sign(s.key, msg))
}

func readRegular(path string, max int64) ([]byte, error) {
	f, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil {
		return nil, err
	}
	if !info.Mode().IsRegular() || info.Size() < 1 || info.Size() > max {
		return nil, errors.New("invalid registry file")
	}
	data, err := io.ReadAll(io.LimitReader(f, max+1))
	if err != nil || len(data) == 0 || int64(len(data)) > max {
		return nil, errors.New("cannot read registry file")
	}
	return data, nil
}

func LoadSigner(c config.Registry) (*Signer, error) {
	data, err := readRegular(c.PrivateKey, 16384)
	if err != nil {
		return nil, err
	}
	defer clear(data)
	block, rest := pem.Decode(bytes.TrimSpace(data))
	if !bytes.HasPrefix(bytes.TrimSpace(data), []byte("-----BEGIN PRIVATE KEY-----")) || block == nil || block.Type != "PRIVATE KEY" || len(block.Headers) != 0 || len(rest) != 0 {
		return nil, errors.New("invalid deployment key PEM")
	}
	defer clear(block.Bytes)
	parsed, err := x509.ParsePKCS8PrivateKey(block.Bytes)
	key, ok := parsed.(ed25519.PrivateKey)
	if err != nil || !ok {
		return nil, errors.New("invalid deployment signing key")
	}
	der, err := readRegular(c.PublicKey, 4096)
	if err != nil {
		return nil, err
	}
	pub, err := crypto.PublicKey(der)
	if err != nil || !pub.Equal(key.Public()) {
		return nil, errors.New("deployment keys do not match")
	}
	encoded, err := x509.MarshalPKIXPublicKey(pub)
	if err != nil || !bytes.Equal(der, encoded) {
		return nil, errors.New("expected DER deployment key")
	}
	return &Signer{key, base64.StdEncoding.EncodeToString(der), crypto.SHA256(der)}, nil
}

func regular(path string) (bool, error) {
	info, err := os.Lstat(path)
	if errors.Is(err, os.ErrNotExist) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	if !info.Mode().IsRegular() {
		return false, errors.New("expected regular registry file")
	}
	return true, nil
}

func InspectNode(c config.Registry) (string, string) {
	state, signer := ObserveNode(c)
	if signer != nil {
		return state, signer.Fingerprint
	}
	return state, ""
}
func ObserveNode(c config.Registry) (string, *Signer) {
	private, err := regular(c.PrivateKey)
	public, e := regular(c.PublicKey)
	if err != nil || e != nil || private != public {
		return "INCOMPLETE", nil
	}
	if !private {
		return "MISSING", nil
	}
	signer, err := LoadSigner(c)
	if err != nil {
		return "INCOMPLETE", nil
	}
	return "READY", signer
}

func directory(path string) (*os.File, error) {
	return os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_DIRECTORY, 0)
}
func syncDirectory(path string) error {
	fd, err := directory(path)
	if err != nil {
		return err
	}
	defer fd.Close()
	return fd.Sync()
}
func prepareParent(path string) error {
	if parent := filepath.Dir(path); parent != path {
		if err := prepareParent(parent); err != nil {
			return err
		}
	}
	info, err := os.Lstat(path)
	if errors.Is(err, os.ErrNotExist) {
		if err = os.Mkdir(path, 0700); err == nil {
			return syncDirectory(filepath.Dir(path))
		}
		if !errors.Is(err, os.ErrExist) {
			return err
		}
		info, err = os.Lstat(path)
	}
	if err != nil {
		return err
	}
	if !info.IsDir() {
		return errors.New("unsafe registry directory")
	}
	return nil
}

// Files are synced before publication. Link refuses to replace an existing key.
func writeAtomic(target string, data []byte, mode os.FileMode, replace bool) error {
	parent := filepath.Dir(target)
	file, err := os.CreateTemp(parent, ".registry-")
	if err != nil {
		return err
	}
	path := file.Name()
	defer os.Remove(path)
	if err = file.Chmod(mode); err == nil {
		_, err = file.Write(data)
	}
	if err == nil {
		err = file.Sync()
	}
	closeErr := file.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	if replace {
		err = os.Rename(path, target)
	} else {
		err = os.Link(path, target)
		if err == nil {
			err = os.Remove(path)
		}
	}
	if err != nil {
		return err
	}
	return syncDirectory(parent)
}

func preserved(dir string) (bool, error) {
	fd, err := directory(dir)
	if errors.Is(err, os.ErrNotExist) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	defer fd.Close()
	names, err := fd.Readdirnames(1)
	if errors.Is(err, io.EOF) {
		return false, nil
	}
	return len(names) > 0, err
}

func InitializeNode(c config.Registry) (*Signer, error) {
	private, err := filepath.Abs(c.PrivateKey)
	if err != nil {
		return nil, err
	}
	public, err := filepath.Abs(c.PublicKey)
	if err != nil || private == public {
		return nil, errors.New("invalid registry key paths")
	}
	for _, path := range []string{private, public} {
		parent := filepath.Dir(path)
		if err := prepareParent(parent); err != nil {
			return nil, err
		}
		info, err := os.Lstat(parent)
		if err != nil || !info.IsDir() || info.Mode().Perm()&0077 != 0 {
			return nil, errors.New("deployment key directory must be owner-only")
		}
	}
	lock, err := directory(filepath.Dir(private))
	if err != nil {
		return nil, err
	}
	defer lock.Close()
	if err = syscall.Flock(int(lock.Fd()), syscall.LOCK_EX); err != nil {
		return nil, err
	}
	priv, err := regular(private)
	if err != nil {
		return nil, err
	}
	pub, err := regular(public)
	if err != nil {
		return nil, err
	}
	state, err := preserved(c.StateDir)
	if err != nil {
		return nil, err
	}
	if priv && pub {
		for path, mode := range map[string]os.FileMode{private: 0600, public: 0644} {
			fd, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
			if err != nil {
				return nil, err
			}
			err = fd.Chmod(mode)
			fd.Close()
			if err != nil {
				return nil, err
			}
		}
		return LoadSigner(c)
	}
	if state || priv {
		return nil, errors.New("cannot replace preserved registry identity")
	}
	// Interrupted first registration may leave only the public key.
	if pub {
		if err = os.Remove(public); err != nil {
			return nil, err
		}
		if err = syncDirectory(filepath.Dir(public)); err != nil {
			return nil, err
		}
	}
	pk, sk, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		return nil, err
	}
	defer clear(sk)
	der, err := x509.MarshalPKIXPublicKey(pk)
	if err != nil {
		return nil, err
	}
	key, err := x509.MarshalPKCS8PrivateKey(sk)
	if err != nil {
		return nil, err
	}
	defer clear(key)
	data := pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: key})
	defer clear(data)
	if err = writeAtomic(public, der, 0644, false); err != nil {
		return nil, err
	}
	if err = writeAtomic(private, data, 0600, false); err != nil {
		if ok, e := regular(private); e == nil && !ok {
			_ = os.Remove(public)
			_ = syncDirectory(filepath.Dir(public))
		}
		return nil, err
	}
	return LoadSigner(c)
}
