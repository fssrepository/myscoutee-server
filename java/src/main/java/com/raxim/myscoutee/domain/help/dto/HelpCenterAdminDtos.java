package com.raxim.myscoutee.domain.help.dto;

import java.util.List;
import com.raxim.myscoutee.domain.help.dto.HelpCenterDtos.HelpCenterSectionDto;

public final class HelpCenterAdminDtos {
    private HelpCenterAdminDtos() {}

    public record HelpCenterRevisionSaveRequestDto(
            String actorUserId,
            String baseRevisionId,
            String contextKey,
            String lang,
            String title,
            String summary,
            String description,
            String headerColor,
            String presentation,
            List<HelpCenterSectionDto> sections) {}

    public record HelpCenterAdminActionRequestDto(String actorUserId) {}
}
