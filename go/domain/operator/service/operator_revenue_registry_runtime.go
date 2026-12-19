package service

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	"github.com/fssrepository/myscoutee-server/go/domain/registry"
)

func (s OperatorRegistry) reporting(ctx context.Context) (*registry.Network, string) {
	row, status := s.load(ctx)
	if status != 200 {
		return nil, "REGISTRY_READ_FAILED"
	}
	if row["version"] == nil {
		return nil, "REGISTRY_NOT_CONFIGURED"
	}
	if row["enabled"] != true {
		return nil, "REGISTRY_DISABLED"
	}
	node, enrollment, selection := nested(row, "nodeIdentity"), nested(row, "enrollment"), nested(row, "selection")
	if row["lifecycle"] != "REGISTERED" || selection == nil || node["state"] != "READY" || mapper.Text(enrollment, "deploymentCode") == "" {
		return nil, "DEPLOYMENT_NOT_REGISTERED"
	}
	if !s.Config.OutboundAllowed {
		return nil, "REGISTRY_OUTBOUND_DISABLED"
	}
	n, code := s.networkFor(row, false)
	if code != 200 {
		return nil, "REGISTRY_EVIDENCE_INVALID"
	}
	if err := n.VerifyReporting(mapper.Text(selection, "protocolVersion"), mapper.Text(selection, "registryKeyId"), mapper.Text(node, "publicKeyFingerprint"), mapper.Text(enrollment, "installationTestBatchId")); err != nil {
		n.Close()
		return nil, "REGISTRY_EVIDENCE_INVALID"
	}
	return n, ""
}
