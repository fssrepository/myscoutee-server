package com.raxim.myscoutee.domain.platform.repository;

import com.raxim.myscoutee.domain.platform.document.DeploymentConfiguration;

public interface DeploymentConfigurationRepository
        extends DeploymentConfigurations<DeploymentConfiguration>,
                com.raxim.myscoutee.domain.platform.api.DeploymentSettings {
    @Override
    java.util.Optional<DeploymentConfiguration> findById(String id);
}
