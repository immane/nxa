pub(crate) fn resolve_credential(
    config: &nxa_config::UserConfig,
    path: Option<&std::path::Path>,
    credential: &nxa_config::CredentialRef,
) -> Result<String, nxa_config::ConfigError> {
    use nxa_bootstrap::session::resolve_provider_credential;
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    return resolve_provider_credential(config, path, None, credential);
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    resolve_provider_credential(config, path, credential)
}
