package com.raxim.myscoutee.domain.platform.controller;

import org.springframework.security.access.prepost.PreAuthorize;
import org.springframework.web.bind.annotation.PutMapping;
import org.springframework.web.bind.annotation.RequestBody;
import org.springframework.web.bind.annotation.RequestMapping;
import org.springframework.web.bind.annotation.RestController;
import com.raxim.myscoutee.domain.platform.dto.OperatorConfigurationDtos.OperatorConfigurationDto;
import com.raxim.myscoutee.domain.platform.dto.OperatorConfigurationDtos.OperatorConfigurationUpdateDto;
import com.raxim.myscoutee.domain.platform.api.DeploymentConfigurationManagement;
import jakarta.validation.Valid;

@RestController
@RequestMapping("/operator/configuration")
@PreAuthorize("hasAuthority('O')")
public class OperatorConfigurationController
        extends DeploymentEndpoints<OperatorConfigurationDto, OperatorConfigurationUpdateDto> {
    public OperatorConfigurationController(
            DeploymentConfigurationManagement<?, OperatorConfigurationDto, OperatorConfigurationUpdateDto> service) {
        super(service);
    }

    @PutMapping
    public OperatorConfigurationDto update(
            @Valid @RequestBody OperatorConfigurationUpdateDto request) {
        return service.update(request);
    }
}
