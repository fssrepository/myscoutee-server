use super::operator_registry::OperatorRegistry;
use crate::domain::registry::Network;
use myscoutee_base::domain::chat::mapper::chat::text;

impl OperatorRegistry<'_> {
    pub(super) async fn reporting(&self) -> Result<Network, &'static str> {
        let row = self.load().await.map_err(|_| "REGISTRY_READ_FAILED")?;
        if !row.contains_key("version") {
            return Err("REGISTRY_NOT_CONFIGURED");
        }
        if !row.get_bool("enabled").unwrap_or(false) {
            return Err("REGISTRY_DISABLED");
        }
        let unregistered = "DEPLOYMENT_NOT_REGISTERED";
        let selection = row.get_document("selection").map_err(|_| unregistered)?;
        let node = row.get_document("nodeIdentity").map_err(|_| unregistered)?;
        let enrollment = row.get_document("enrollment").map_err(|_| unregistered)?;
        if text(&row, "lifecycle") != "REGISTERED"
            || text(node, "state") != "READY"
            || text(enrollment, "deploymentCode").is_empty()
        {
            return Err(unregistered);
        }
        if !self.config.outbound_allowed {
            return Err("REGISTRY_OUTBOUND_DISABLED");
        }
        let invalid = "REGISTRY_EVIDENCE_INVALID";
        let n = self.network_for(&row, false).await.map_err(|_| invalid)?;
        n.verify_reporting(
            text(selection, "protocolVersion"),
            text(selection, "registryKeyId"),
            text(node, "publicKeyFingerprint"),
            text(enrollment, "installationTestBatchId"),
        )
        .map_err(|_| invalid)?;
        Ok(n)
    }
}
