package registry

import (
	"bytes"
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"unicode/utf8"

	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
)

type archiveManifest struct {
	Schema        int    `json:"schema_version"`
	ID            string `json:"archive_id"`
	BaseURL       string `json:"registry_base_url"`
	Scope         string `json:"registry_scope"`
	KeyID         string `json:"registry_key_id"`
	Fingerprint   string `json:"registry_public_key_fingerprint"`
	Deployment    string `json:"deployment_id"`
	Index         int64  `json:"deactivation_audit_index"`
	Hash          string `json:"deactivation_audit_hash"`
	DeactivatedAt string `json:"deactivated_at"`
	ArchivedAt    string `json:"archived_at"`
	ArchivedBy    string `json:"archived_by"`
}
type BindingArchive struct{ active, archive string }

func manifest(path string) (archiveManifest, error) {
	var m archiveManifest
	dir, err := directory(path)
	if err != nil {
		return m, ErrState
	}
	dir.Close()
	if ok, err := readStored(filepath.Join(path, "archive-manifest.json"), &m); err != nil || !ok || m.Schema != 1 || !actionPattern.MatchString(m.ID) || filepath.Base(path) != "binding-"+m.ID {
		return m, ErrState
	}
	return m, nil
}
func (n *Network) reconnect(ctx context.Context) error {
	root := filepath.Join(n.store.dir, "archives")
	dir, err := directory(root)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return ErrState
	}
	defer dir.Close()
	files, err := dir.ReadDir(-1)
	if err != nil {
		return ErrState
	}
	for _, f := range files {
		if !strings.HasPrefix(f.Name(), "binding-") {
			continue
		}
		m, err := manifest(filepath.Join(root, f.Name()))
		if err != nil {
			return err
		}
		if m.Deployment == n.DeploymentID() && m.Scope == n.Scope() && m.Fingerprint == n.state.TrustedFingerprint {
			entries, err := n.journal()
			if err != nil {
				return err
			}
			for i := range entries {
				if a := entries[i].Action; a == p.OperatorActionDeactivateDeployment || a == p.OperatorActionReactivateDeployment {
					return nil
				}
			}
			_, err = n.Apply(ctx, p.OperatorActionRequest{Action: p.OperatorActionReactivateDeployment})
			return err
		}
	}
	return nil
}

func bindingFiles(dir string) ([]string, error) {
	fd, err := directory(filepath.Join(dir, "receipts"))
	if err != nil {
		return nil, ErrState
	}
	defer fd.Close()
	files, err := fd.ReadDir(-1)
	if err != nil {
		return nil, ErrState
	}
	names := make([]string, 0, len(files)+1)
	for _, f := range files {
		if !f.Type().IsRegular() {
			return nil, ErrState
		}
		names = append(names, filepath.Join("receipts", f.Name()))
	}
	return append(names, "deployment-state.json"), nil
}
func syncBinding(dir string) error {
	if err := syncDirectory(filepath.Join(dir, "receipts")); err != nil {
		return err
	}
	return syncDirectory(dir)
}

// Restore only missing files. An active binding with different contents wins.
func (a *BindingArchive) Restore() error {
	if _, err := manifest(a.archive); err != nil {
		return err
	}
	files, err := bindingFiles(a.archive)
	if err != nil {
		return err
	}
	for _, name := range files {
		src, err := readRegular(filepath.Join(a.archive, name), stateLimit)
		if err != nil {
			return ErrState
		}
		target := filepath.Join(a.active, name)
		if found, err := regular(target); err != nil {
			return ErrState
		} else if found {
			v, err := readRegular(target, stateLimit)
			if err != nil || !bytes.Equal(src, v) {
				return ErrState
			}
		} else if writeAtomic(target, src, 0600, false) != nil {
			return ErrState
		}
	}
	return syncBinding(a.active)
}

func (a *BindingArchive) publish(m archiveManifest, files []string) error {
	if _, err := os.Lstat(a.archive); err == nil {
		old, err := manifest(a.archive)
		if err != nil {
			return err
		}
		old.ArchivedAt, old.ArchivedBy = m.ArchivedAt, m.ArchivedBy
		if old != m {
			return ErrState
		}
		return nil
	} else if !errors.Is(err, os.ErrNotExist) {
		return ErrState
	}
	root := filepath.Dir(a.archive)
	stage, err := os.MkdirTemp(root, ".binding-")
	if err != nil {
		return ErrState
	}
	defer os.RemoveAll(stage)
	if os.Mkdir(filepath.Join(stage, "receipts"), 0700) != nil {
		return ErrState
	}
	for _, name := range files {
		data, err := readRegular(filepath.Join(a.active, name), stateLimit)
		if err != nil || writeAtomic(filepath.Join(stage, name), data, 0600, false) != nil {
			return ErrState
		}
	}
	if writeStored(filepath.Join(stage, "archive-manifest.json"), m, false) != nil || syncBinding(stage) != nil || os.Rename(stage, a.archive) != nil || syncDirectory(root) != nil {
		return ErrState
	}
	return nil
}

func (n *Network) Archive(r p.OperatorActionReceipt, at, actor string) (*BindingArchive, error) {
	if r.Action != p.OperatorActionDeactivateDeployment || r.DeploymentID != n.DeploymentID() || r.SubjectDeploymentID != n.DeploymentID() || r.RegistryScope != n.Scope() || r.RegistryKeyID != n.keyID() ||
		!actionPattern.MatchString(r.ActionID) || !canonical(actor) || utf8.RuneCountInString(actor) > 512 || len(n.Config.BaseURL) > 2048 || !utc(at) {
		return nil, ErrState
	}
	dir := n.store.dir
	var e journalEntry
	if ok, err := readStored(filepath.Join(dir, "receipts", "operator-action-"+r.ActionID+".json"), &e); err != nil || !ok || e.Receipt != r || !n.verifyEntry(&e) {
		return nil, ErrState
	}
	m := archiveManifest{1, r.ActionID, n.Config.BaseURL, n.Scope(), n.keyID(), n.state.TrustedFingerprint, n.DeploymentID(), r.AuditIndex, r.AuditHash, r.AcceptedAt, at, actor}
	root := filepath.Join(dir, "archives")
	if prepareParent(root) != nil {
		return nil, ErrState
	}
	fd, err := directory(root)
	if err != nil {
		return nil, ErrState
	}
	err = fd.Chmod(0700)
	fd.Close()
	if err != nil {
		return nil, ErrState
	}
	a := &BindingArchive{dir, filepath.Join(root, "binding-"+m.ID)}
	files, err := bindingFiles(dir)
	if err != nil || a.publish(m, files) != nil {
		return nil, ErrState
	}
	if _, err = bindingFiles(a.archive); err != nil {
		return nil, ErrState
	}
	for _, file := range files {
		active, x := readRegular(filepath.Join(dir, file), stateLimit)
		archived, y := readRegular(filepath.Join(a.archive, file), stateLimit)
		if x != nil || y != nil || !bytes.Equal(active, archived) {
			return nil, ErrState
		}
	}
	for _, file := range files {
		if err = os.Remove(filepath.Join(dir, file)); err != nil {
			break
		}
	}
	if err == nil {
		err = syncBinding(dir)
	}
	if err != nil {
		return nil, errors.Join(ErrState, a.Restore())
	}
	return a, nil
}
