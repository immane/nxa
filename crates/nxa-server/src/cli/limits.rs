#[cfg(test)]
pub(super) fn server_runtime_limits() -> nxa_core::Limits {
    nxa_config::SettingsProfile::Server.default_limits()
}
