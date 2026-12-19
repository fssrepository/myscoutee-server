pub(crate) fn account_path(path: &str) -> bool {
    if [
        "groups",
        "notifications",
        "i18n",
        "admin",
        "operator",
        "privacy",
        "help",
        "terms",
        "explanations",
    ]
    .contains(&path.split('/').nth(1).unwrap_or_default())
    {
        return true;
    }
    path.starts_with("/integrations/v1/")
        || matches!(
            path,
            "/auth/me/logout"
                | "/auth/me/delete"
                | "/auth/me/feedback"
                | "/auth/me/partner-invite/claim"
        )
        || (path.starts_with("/auth/") && path != "/auth/me" && !path.starts_with("/auth/me/"))
}
