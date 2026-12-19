package registry

import (
	"context"
	"crypto/ed25519"
	"crypto/x509"
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/security/crypto"
	"github.com/fssrepository/myscoutee-base/server/go/domain/platform/api"
	"github.com/fssrepository/myscoutee-base/server/go/domain/platform/dto"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"net/url"
	"regexp"
	"strings"
)

type AnnouncementQuery struct {
	Kind, Severity, Channel, Cursor string
	Limit                           *int32
	IncludeExpired                  bool
}
type announcementCursor struct {
	p.AnnouncementSnapshot
	Version int   `json:"version"`
	After   int64 `json:"after_sequence"`
}

var (
	announcementSnapshotID = regexp.MustCompile("^annsnap_[0-9a-f]{32}$")
	releaseChannel         = regexp.MustCompile("^[a-z][a-z0-9._-]{0,31}$")
)

func announcementKind(v string) bool {
	return v == "GENERAL" || v == "UPDATE" || v == "MAINTENANCE" || v == "SECURITY"
}
func announcementSeverity(v string) bool {
	return v == "INFO" || v == "NOTICE" || v == "WARNING" || v == "CRITICAL"
}
func (q AnnouncementQuery) matches(s p.AnnouncementSnapshot) bool {
	return q.Kind == s.Kind && q.Severity == s.Severity && q.Channel == s.Channel && q.IncludeExpired == s.IncludeExpired && announcementSnapshotID.MatchString(s.SnapshotID) && utc(s.AsOf) && s.ThroughSequence >= 0 && crypto.ValidHash(s.AnnouncementHeadHash) && utc(s.CreatedAt)
}
func (n *Network) announcementCursor(q AnnouncementQuery, value string) (*announcementCursor, error) {
	if value == "" {
		return nil, nil
	}
	raw, sig, err := decodeCursor(value)
	if err != nil || !ed25519.Verify(n.key, append([]byte("myscoutee-registry-announcement-cursor-v1\n"), raw...), sig) {
		return nil, ErrInput
	}
	var c announcementCursor
	if json.Unmarshal(raw, &c) != nil || c.Version != 1 || c.After <= 0 || c.After > c.ThroughSequence || !q.matches(c.AnnouncementSnapshot) {
		return nil, ErrInput
	}
	return &c, nil
}
func (c *announcementCursor) matches(s p.AnnouncementSnapshot) bool {
	return c == nil || c.SnapshotID == s.SnapshotID && c.AsOf == s.AsOf && c.ThroughSequence == s.ThroughSequence && c.AnnouncementHeadHash == s.AnnouncementHeadHash && c.CreatedAt == s.CreatedAt
}

type releaseVerifier struct {
	key ed25519.PublicKey
	id  string
}

func packageVerifier(path string) (releaseVerifier, error) {
	ok, err := regular(path)
	if err != nil {
		return releaseVerifier{}, ErrState
	}
	if !ok {
		return releaseVerifier{}, nil
	}
	data, err := readRegular(path, 4096)
	if err != nil {
		return releaseVerifier{}, ErrState
	}
	key, err := crypto.PublicKey(data)
	if err != nil {
		return releaseVerifier{}, ErrState
	}
	der, err := x509.MarshalPKIXPublicKey(key)
	if err != nil {
		return releaseVerifier{}, ErrState
	}
	return releaseVerifier{key, api.SigningKeyID(der)}, nil
}
func (v releaseVerifier) manifest(m *api.UpdateManifest, published string) (*dto.OperatorUpdateManifestDTO, string, error) {
	if m == nil {
		return nil, p.ZeroHash, nil
	}
	ver, a := api.ParseVersion(m.ReleaseVersion)
	low, b := api.ParseVersion(m.MinimumCompatibleVersion)
	high, c := api.ParseVersion(m.MaximumCompatibleVersion)
	u, d := url.Parse(m.ArtifactURL)
	sig, e := crypto.StandardBase64(m.PackageSignature)
	if m.ManifestVersion != api.ManifestVersion || a != nil || b != nil || c != nil || low.Compare(high) > 0 || !releaseChannel.MatchString(m.Channel) || m.PublishedAt != published || d != nil || !secureURL(m.ArtifactURL) || !strings.HasSuffix(strings.ToLower(u.Path), ".deb") ||
		m.ArtifactSizeBytes == nil || *m.ArtifactSizeBytes < 1 || *m.ArtifactSizeBytes > 17179869184 || !crypto.ValidHash(m.ArtifactSha256) || !api.ValidSigningKeyID(m.PackageSigningKeyID) || e != nil || len(sig) != 64 ||
		!secureURL(m.ReleaseNotesURL) || m.BackupRequired == nil || m.ExpectedDowntimeSeconds == nil || *m.ExpectedDowntimeSeconds < 0 || *m.ExpectedDowntimeSeconds > 86400 {
		return nil, "", ErrProtocol
	}
	different := func(raw string) bool {
		other, err := api.ParseVersion(raw)
		return err == nil && ver.Compare(other) != 0
	}
	switch m.Status {
	case "AVAILABLE":
		if m.SupersededByVersion != "" || m.RevocationReason != "" || m.SupersedesVersion != "" && !different(m.SupersedesVersion) {
			return nil, "", ErrProtocol
		}
	case "SUPERSEDED":
		if m.SupersedesVersion != "" || m.RevocationReason != "" || !different(m.SupersededByVersion) {
			return nil, "", ErrProtocol
		}
	case "REVOKED":
		if m.SupersedesVersion != "" || m.SupersededByVersion != "" || !canonical(strings.TrimSpace(m.RevocationReason)) || len([]rune(m.RevocationReason)) > 1000 {
			return nil, "", ErrProtocol
		}
	default:
		return nil, "", ErrProtocol
	}
	data, err := m.Canonical()
	if err != nil {
		return nil, "", ErrProtocol
	}
	matches := v.key != nil && v.id == m.PackageSigningKeyID
	var verified bool
	if matches {
		payload, err := m.ReleasePackage()
		verified = err == nil && ed25519.Verify(v.key, payload, sig)
	}
	return &dto.OperatorUpdateManifestDTO{ManifestVersion: m.ManifestVersion,
		ReleaseVersion:           m.ReleaseVersion,
		Channel:                  m.Channel,
		PublishedAt:              m.PublishedAt,
		MinimumCompatibleVersion: m.MinimumCompatibleVersion,
		MaximumCompatibleVersion: m.MaximumCompatibleVersion,
		ArtifactURL:              m.ArtifactURL,
		ArtifactSizeBytes:        *m.ArtifactSizeBytes,
		ArtifactSha256:           m.ArtifactSha256,
		PackageSigningKeyID:      m.PackageSigningKeyID,
		PackageSignature:         m.PackageSignature,
		ReleaseNotesURL:          m.ReleaseNotesURL,
		BackupRequired:           *m.BackupRequired,
		ExpectedDowntimeSeconds:  *m.ExpectedDowntimeSeconds,
		Status:                   m.Status,
		SupersedesVersion:        m.SupersedesVersion,
		SupersededByVersion:      m.SupersededByVersion,
		RevocationReason:         m.RevocationReason, PackageSigningKeyConfigured: v.key != nil, PackageSigningKeyMatches: matches, PackageSignatureVerified: verified}, crypto.SHA256(data), nil
}

type announcement struct {
	p.AnnouncementEntry
	Manifest *api.UpdateManifest `json:"update_manifest"`
}

func pointer(s string) *string {
	if s == "" {
		return nil
	}
	return &s
}
func (n *Network) announcement(e *announcement, v releaseVerifier) (dto.OperatorAnnouncementDTO, error) {
	var item dto.OperatorAnnouncementDTO
	if e.ProtocolVersion != p.Version || e.RegistryScope != n.Scope() || e.RegistryKeyID != n.keyID() || !api.ValidAnnouncementID(e.AnnouncementID) || !tokenPattern.MatchString(e.PublicationID) ||
		!announcementKind(e.Kind) || !announcementSeverity(e.Severity) || !utc(e.PublishedAt) || e.ExpiresAt != "" && !utc(e.ExpiresAt) || !utc(e.AcceptedAt) || e.Manifest != nil && e.Kind != "UPDATE" {
		return item, ErrProtocol
	}
	manifest, hash, err := v.manifest(e.Manifest, e.PublishedAt)
	if err != nil || e.UpdateManifestHash != hash || p.Digest(p.AnnouncementContentMessage(e.TitleKey, e.BodyKey, e.Localizations)) != e.ContentHash ||
		p.Digest(p.AnnouncementLinksMessage(e.Links)) != e.LinksHash || !crypto.ValidHash(e.PreviousAnnouncementHash) || p.Digest(p.AnnouncementEntryMessage(e.AnnouncementEntry)) != e.AnnouncementHash ||
		!n.signed(p.AnnouncementReceiptMessage(e.AnnouncementEntry), e.Signature) {
		return item, ErrProtocol
	}
	item = dto.OperatorAnnouncementDTO{Sequence: e.Sequence, AnnouncementID: e.AnnouncementID, Kind: e.Kind, Severity: e.Severity, PublishedAt: e.PublishedAt, ExpiresAt: pointer(e.ExpiresAt), TitleKey: pointer(e.TitleKey), BodyKey: pointer(e.BodyKey), UpdateManifest: manifest, UpdateManifestHash: hash, AnnouncementHash: e.AnnouncementHash,
		Localizations: make([]dto.OperatorAnnouncementLocalizationDTO, len(e.Localizations)), Links: make([]dto.OperatorAnnouncementLinkDTO, len(e.Links))}
	for i, l := range e.Localizations {
		item.Localizations[i] = dto.OperatorAnnouncementLocalizationDTO{Locale: l.Locale, Title: l.Title, Body: l.Body}
	}
	for i, l := range e.Links {
		item.Links[i] = dto.OperatorAnnouncementLinkDTO{Relation: l.Relation, URL: l.URL}
	}
	return item, nil
}
func (n *Network) Announcements(ctx context.Context, q AnnouncementQuery) (*dto.OperatorAnnouncementPageDTO, error) {
	params := url.Values{}
	if q.Kind != "" && !announcementKind(q.Kind) || q.Severity != "" && !announcementSeverity(q.Severity) || q.Channel != "" && (!canonical(q.Channel) || q.Kind != "" && q.Kind != "UPDATE") || queryLimit(q.Limit, 100, params) != nil {
		return nil, ErrInput
	}
	before, err := n.announcementCursor(q, q.Cursor)
	if err != nil {
		return nil, err
	}
	for key, value := range map[string]string{"kind": q.Kind, "severity": q.Severity, "channel": q.Channel, "cursor": q.Cursor} {
		if value != "" {
			params.Set(key, value)
		}
	}
	if q.IncludeExpired {
		params.Set("include_expired", "true")
	}
	var page struct {
		Snapshot struct {
			p.AnnouncementSnapshot
			Through *int64 `json:"through_sequence"`
			Expired *bool  `json:"include_expired"`
		} `json:"snapshot"`
		Items []announcement `json:"items"`
		Next  string         `json:"next_cursor"`
	}
	path := p.AnnouncementPath
	if len(params) > 0 {
		path += "?" + params.Encode()
	}
	if err = n.request(ctx, path, nil, &page); err != nil {
		return nil, err
	}
	if page.Items == nil || page.Snapshot.Through == nil || page.Snapshot.Expired == nil {
		return nil, ErrProtocol
	}
	s := page.Snapshot.AnnouncementSnapshot
	s.ThroughSequence, s.IncludeExpired = *page.Snapshot.Through, *page.Snapshot.Expired
	after, err := n.announcementCursor(q, page.Next)
	if err != nil || !q.matches(s) || !before.matches(s) || !after.matches(s) || s.RegistryScope != n.Scope() || s.RegistryKeyID != n.keyID() || s.SnapshotHash != p.Digest(p.AnnouncementSnapshotHashMessage(s)) || !n.signed(p.AnnouncementSnapshotReceiptMessage(s), s.Signature) {
		return nil, ErrProtocol
	}
	verifier, err := packageVerifier(n.Config.PackageKey)
	if err != nil {
		return nil, err
	}
	result := dto.OperatorAnnouncementPageDTO{Snapshot: &dto.OperatorAnnouncementSnapshotDTO{SnapshotID: s.SnapshotID,
		AsOf:                 s.AsOf,
		ThroughSequence:      s.ThroughSequence,
		AnnouncementHeadHash: s.AnnouncementHeadHash,
		Kind:                 s.Kind,
		Severity:             s.Severity,
		Channel:              s.Channel,
		IncludeExpired:       s.IncludeExpired,
		CreatedAt:            s.CreatedAt,
		SnapshotHash:         s.SnapshotHash}, NextCursor: page.Next, Items: make([]dto.OperatorAnnouncementDTO, len(page.Items))}
	for i := range page.Items {
		e := &page.Items[i]
		if e.Sequence <= 0 || e.Sequence > s.ThroughSequence || i > 0 && e.Sequence >= page.Items[i-1].Sequence {
			return nil, ErrProtocol
		}
		result.Items[i], err = n.announcement(e, verifier)
		if err != nil {
			return nil, err
		}
	}
	return &result, nil
}
