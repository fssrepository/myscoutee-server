package service

import (
	"github.com/fssrepository/myscoutee-base/server/go/domain/chat/mapper"
	p "github.com/fssrepository/myscoutee-registry/registry/protocol"
	"go.mongodb.org/mongo-driver/v2/bson"
)

// Registry JSON and Spring Data BSON use different field names for signed receipts.
func storeIdentityLink(v p.GlobalIdentityLink) bson.M {
	m := bson.M{
		"linkId":           v.LinkID,
		"deploymentId":     v.DeploymentID,
		"status":           v.Status,
		"keyVersion":       v.KeyVersion,
		"suite":            v.Suite,
		"activeFromPeriod": v.ActiveFromPeriod,
		"consentVersion":   v.ConsentVersion,
		"verifiedAt":       v.VerifiedAt,
		"latestEventIndex": v.LatestEventIndex,
		"latestEventHash":  v.LatestEventHash,
	}
	if v.InactiveFromPeriod != "" {
		m["inactiveFromPeriod"] = v.InactiveFromPeriod
	}
	return m
}
func readIdentityLink(m bson.M) p.GlobalIdentityLink {
	return p.GlobalIdentityLink{
		LinkID:             mapper.Text(m, "linkId"),
		DeploymentID:       mapper.Text(m, "deploymentId"),
		Status:             mapper.Text(m, "status"),
		KeyVersion:         reportLong(m, "keyVersion"),
		Suite:              mapper.Text(m, "suite"),
		ActiveFromPeriod:   mapper.Text(m, "activeFromPeriod"),
		InactiveFromPeriod: mapper.Text(m, "inactiveFromPeriod"),
		ConsentVersion:     mapper.Text(m, "consentVersion"),
		VerifiedAt:         mapper.Text(m, "verifiedAt"),
		LatestEventIndex:   reportLong(m, "latestEventIndex"),
		LatestEventHash:    mapper.Text(m, "latestEventHash"),
	}
}

func storeIdentityEvent(v p.GlobalIdentityEvent) bson.M {
	m := bson.M{
		"eventIndex":          v.EventIndex,
		"eventId":             v.EventID,
		"action":              v.Action,
		"period":              v.Period,
		"aggregateCommitment": v.AggregateCommitment,
		"reportedCount":       v.ReportedCount,
		"deduplicatedCount":   v.DeduplicatedCount,
		"acceptedAt":          v.AcceptedAt,
		"previousEventHash":   v.PreviousEventHash,
		"eventHash":           v.EventHash,
		"registryScope":       v.RegistryScope,
		"registryKeyId":       v.RegistryKeyID,
		"signature":           v.Signature,
	}
	if v.DeploymentID != "" {
		m["deploymentId"] = v.DeploymentID
	}
	return m
}
func readIdentityEvent(m bson.M) p.GlobalIdentityEvent {
	return p.GlobalIdentityEvent{
		EventIndex:          reportLong(m, "eventIndex"),
		EventID:             mapper.Text(m, "eventId"),
		Action:              mapper.Text(m, "action"),
		DeploymentID:        mapper.Text(m, "deploymentId"),
		Period:              mapper.Text(m, "period"),
		AggregateCommitment: mapper.Text(m, "aggregateCommitment"),
		ReportedCount:       reportLong(m, "reportedCount"),
		DeduplicatedCount:   reportLong(m, "deduplicatedCount"),
		AcceptedAt:          mapper.Text(m, "acceptedAt"),
		PreviousEventHash:   mapper.Text(m, "previousEventHash"),
		EventHash:           mapper.Text(m, "eventHash"),
		RegistryScope:       mapper.Text(m, "registryScope"),
		RegistryKeyID:       mapper.Text(m, "registryKeyId"),
		Signature:           mapper.Text(m, "signature"),
	}
}

func storeIdentityMutationResponse(v p.GlobalIdentityMutationResponse) bson.M {
	m := bson.M{
		"protocolVersion":   v.ProtocolVersion,
		"registryScope":     v.RegistryScope,
		"link":              storeIdentityLink(v.Link),
		"event":             storeIdentityEvent(v.Event),
		"registryPublicKey": v.RegistryPublicKey,
		"duplicate":         v.Duplicate,
	}

	return m
}
func readIdentityMutationResponse(m bson.M) p.GlobalIdentityMutationResponse {
	return p.GlobalIdentityMutationResponse{
		ProtocolVersion:   mapper.Text(m, "protocolVersion"),
		RegistryScope:     mapper.Text(m, "registryScope"),
		Link:              readIdentityLink(nested(m, "link")),
		Event:             readIdentityEvent(nested(m, "event")),
		RegistryPublicKey: mapper.Text(m, "registryPublicKey"),
		Duplicate:         m["duplicate"] == true,
	}
}
func storeIdentityDedupSnapshot(v p.GlobalIdentityDedupSnapshot) bson.M {
	m := bson.M{
		"protocolVersion":           v.ProtocolVersion,
		"registryScope":             v.RegistryScope,
		"period":                    v.Period,
		"revision":                  v.Revision,
		"reportedQmauCount":         v.ReportedQMAUCount,
		"linkedObservationCount":    v.LinkedObservationCount,
		"globallyUniqueLinkedCount": v.GloballyUniqueLinkedCount,
		"unlinkedQmauCount":         v.UnlinkedQMAUCount,
		"deduplicatedNetworkQmau":   v.DeduplicatedNetworkQMAU,
		"duplicateReduction":        v.DuplicateReduction,
		"coveredDeploymentCount":    v.CoveredDeploymentCount,
		"aggregateCommitment":       v.AggregateCommitment,
		"throughEventIndex":         v.ThroughEventIndex,
		"throughEventHash":          v.ThroughEventHash,
		"generatedAt":               v.GeneratedAt,
	}

	return m
}
func readIdentityDedupSnapshot(m bson.M) p.GlobalIdentityDedupSnapshot {
	return p.GlobalIdentityDedupSnapshot{
		ProtocolVersion:           mapper.Text(m, "protocolVersion"),
		RegistryScope:             mapper.Text(m, "registryScope"),
		Period:                    mapper.Text(m, "period"),
		Revision:                  reportLong(m, "revision"),
		ReportedQMAUCount:         reportLong(m, "reportedQmauCount"),
		LinkedObservationCount:    reportLong(m, "linkedObservationCount"),
		GloballyUniqueLinkedCount: reportLong(m, "globallyUniqueLinkedCount"),
		UnlinkedQMAUCount:         reportLong(m, "unlinkedQmauCount"),
		DeduplicatedNetworkQMAU:   reportLong(m, "deduplicatedNetworkQmau"),
		DuplicateReduction:        reportLong(m, "duplicateReduction"),
		CoveredDeploymentCount:    reportLong(m, "coveredDeploymentCount"),
		AggregateCommitment:       mapper.Text(m, "aggregateCommitment"),
		ThroughEventIndex:         reportLong(m, "throughEventIndex"),
		ThroughEventHash:          mapper.Text(m, "throughEventHash"),
		GeneratedAt:               mapper.Text(m, "generatedAt"),
	}
}
func storeIdentityPresenceBatchResponse(v p.GlobalIdentityPresenceBatchResponse) bson.M {
	m := bson.M{
		"protocolVersion":      v.ProtocolVersion,
		"registryScope":        v.RegistryScope,
		"submissionId":         v.SubmissionID,
		"deploymentId":         v.DeploymentID,
		"period":               v.Period,
		"revision":             v.Revision,
		"chunkIndex":           int32(v.ChunkIndex),
		"chunkCount":           int32(v.ChunkCount),
		"receivedChunkCount":   int32(v.ReceivedChunkCount),
		"totalCommitmentCount": v.TotalCommitmentCount,
		"commitmentSetHash":    v.CommitmentSetHash,
		"complete":             v.Complete,
		"linkedCount":          v.LinkedCount,
		"unlinkedCount":        v.UnlinkedCount,
		"requestHash":          v.RequestHash,
		"payloadHash":          v.PayloadHash,
		"acceptedAt":           v.AcceptedAt,
		"registryKeyId":        v.RegistryKeyID,
		"registryPublicKey":    v.RegistryPublicKey,
		"receiptHash":          v.ReceiptHash,
		"receiptSignature":     v.ReceiptSignature,
		"duplicate":            v.Duplicate,
	}
	if v.BatchID != "" {
		m["batchId"] = v.BatchID
	}
	if v.Event != nil {
		m["event"] = storeIdentityEvent(*v.Event)
	}
	if v.Snapshot != nil {
		m["snapshot"] = storeIdentityDedupSnapshot(*v.Snapshot)
	}
	return m
}
func readIdentityPresenceBatchResponse(m bson.M) p.GlobalIdentityPresenceBatchResponse {
	var event *p.GlobalIdentityEvent
	var snapshot *p.GlobalIdentityDedupSnapshot
	if e := nested(m, "event"); e != nil {
		value := readIdentityEvent(e)
		event = &value
	}
	if s := nested(m, "snapshot"); s != nil {
		value := readIdentityDedupSnapshot(s)
		snapshot = &value
	}
	return p.GlobalIdentityPresenceBatchResponse{
		ProtocolVersion:      mapper.Text(m, "protocolVersion"),
		RegistryScope:        mapper.Text(m, "registryScope"),
		SubmissionID:         mapper.Text(m, "submissionId"),
		DeploymentID:         mapper.Text(m, "deploymentId"),
		Period:               mapper.Text(m, "period"),
		Revision:             reportLong(m, "revision"),
		ChunkIndex:           reportLong(m, "chunkIndex"),
		ChunkCount:           reportLong(m, "chunkCount"),
		ReceivedChunkCount:   reportLong(m, "receivedChunkCount"),
		TotalCommitmentCount: reportLong(m, "totalCommitmentCount"),
		CommitmentSetHash:    mapper.Text(m, "commitmentSetHash"),
		Complete:             m["complete"] == true,
		BatchID:              mapper.Text(m, "batchId"),
		LinkedCount:          reportLong(m, "linkedCount"),
		UnlinkedCount:        reportLong(m, "unlinkedCount"),
		Event:                event,
		Snapshot:             snapshot,
		RequestHash:          mapper.Text(m, "requestHash"),
		PayloadHash:          mapper.Text(m, "payloadHash"),
		AcceptedAt:           mapper.Text(m, "acceptedAt"),
		RegistryKeyID:        mapper.Text(m, "registryKeyId"),
		RegistryPublicKey:    mapper.Text(m, "registryPublicKey"),
		ReceiptHash:          mapper.Text(m, "receiptHash"),
		ReceiptSignature:     mapper.Text(m, "receiptSignature"),
		Duplicate:            m["duplicate"] == true,
	}
}
