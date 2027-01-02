use super::*;

#[cfg(unix)]
pub(super) fn desktop_project(path: &std::path::Path) -> Option<PathBuf> {
    if !path.is_absolute() || !path.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    crate::projects::validate_project_root(path).ok()
}
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
pub(super) fn desktop_credential() -> String {
    use std::io::Read;

    let mut credential = [0; 64];
    if std::io::stdin().lock().read_exact(&mut credential).is_err()
        || !credential.iter().all(u8::is_ascii_hexdigit)
    {
        eprintln!("nxa-server: Windows desktop handoff credential is missing or invalid");
        std::process::exit(1);
    }
    String::from_utf8(credential.to_vec()).expect("verified ASCII")
}
pub(super) fn print_config_check(
    launch: &ResolvedLaunch,
    check_config: bool,
    print_effective_config: bool,
) {
    if check_config {
        println!("Configuration is valid.");
        std::process::exit(0);
    }
    if print_effective_config {
        let backend = if !launch.tools_real {
            "none"
        } else if launch.execution == ExecutionMode::Container {
            "container"
        } else {
            "local"
        };
        let mode = (backend == "local").then(|| {
            launch
                .settings
                .permission_mode()
                .unwrap_or(if launch.strict_tools {
                    nxa_config::PermissionMode::Strict
                } else {
                    nxa_config::PermissionMode::Development
                })
        });
        println!(
            "{}",
            nxa_config::settings_json_with_execution(&launch.settings, backend, mode)
        );
        std::process::exit(0);
    }
}
pub(super) fn bootstrap_failure(error: BootstrapError) -> ! {
    let code = match error {
        BootstrapError::Configuration { error, path } => {
            eprintln!("nxa-server: {error} ({})", path.display());
            1
        }
        BootstrapError::InvalidOperationalSettings { error, notices } => {
            for notice in notices {
                eprintln!("nxa-server: {notice}");
            }
            eprintln!("nxa-server: invalid operational settings ({error})");
            2
        }
        BootstrapError::WindowsBetaRequiresStrictStartupProject => {
            eprintln!(
                "nxa-server: Windows Beta requires --tools real --strict-tools and an explicit startup project"
            );
            2
        }
        BootstrapError::WindowsProviderConfigurationNeedsStartupProject => {
            eprintln!("nxa-server: Windows provider configuration needs a valid startup project");
            2
        }
        BootstrapError::WindowsStartupProjectCannotBeBound => {
            eprintln!(
                "nxa-server: startup project cannot be bound for Windows provider configuration"
            );
            2
        }
        BootstrapError::WindowsConfigurationStore { error }
        | BootstrapError::WindowsProviderDocument { error } => {
            eprintln!("nxa-server: {error}");
            1
        }
        BootstrapError::WindowsProviderDocumentNotFound => {
            eprintln!("nxa-server: explicit Windows provider document was not found");
            1
        }
        BootstrapError::WindowsProviderConfigurationRequiresEnvironmentCredentials => {
            eprintln!(
                "nxa-server: Windows provider configuration requires environment credential references"
            );
            2
        }
        BootstrapError::InvalidLaunchSelection => usage(),
        BootstrapError::PermissionMode(reason) => {
            eprintln!("nxa-server: {reason}");
            2
        }
        BootstrapError::WindowsRealToolsRequireStrict => {
            eprintln!(
                "nxa-server: Windows real tools require --tools real --strict-tools (read/list only)"
            );
            2
        }
        BootstrapError::WindowsSessionStorePathUnsupported => {
            eprintln!("nxa-server: --session-store is unavailable in the Windows native server");
            2
        }
        BootstrapError::ProjectCatalog { error, path } => {
            eprintln!("nxa-server: {error} ({})", path.display());
            1
        }
        BootstrapError::ContainerFeatureDisabled => {
            eprintln!(
                "nxa-server: container execution is not enabled; rebuild with --features container"
            );
            2
        }
        BootstrapError::ContainerImageDigest => {
            eprintln!("nxa-server: container images must use immutable sha256 digests");
            2
        }
        BootstrapError::SessionStoreUnavailable { detail } => {
            eprintln!("nxa-server: cannot open session store ({detail})");
            1
        }
        BootstrapError::DirectorySessionStoreUnavailable { detail } => {
            eprintln!("nxa-server: cannot open directory session store ({detail})");
            1
        }
    };
    std::process::exit(code);
}
