use super::*;
use nxa_config::UserConfig;
use nxa_frontend::shared_user_config;
use std::path::PathBuf;

fn config_with_mode(
    mode: Option<&str>,
    execution: ExecutionMode,
    root: Option<&str>,
    strict_tools: bool,
) -> SessionConfig {
    let settings = if let Some(mode) = mode {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "nxa-tui-exec-report-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("temporary directory");
        let path = directory.join("base.json");
        std::fs::write(
            &path,
            format!(
                r#"{{"revision":1,"profiles":{{"tui":{{"tools":{{"permission_mode":"{mode}"}}}}}}}}"#
            ),
        )
        .expect("temporary settings");
        let settings =
            nxa_config::load_settings(nxa_config::SettingsProfile::Tui, Some(&path), &[])
                .expect("test settings load");
        std::fs::remove_dir_all(directory).expect("temporary directory removed");
        settings
    } else {
        nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
            .expect("test settings load")
    };
    let mut config = SessionConfig::local(
        shared_user_config(UserConfig::default_config(), None),
        settings,
        None,
    );
    config.tools_root = root.map(PathBuf::from);
    config.strict_tools = strict_tools;
    config.execution = execution;
    config
}

fn ready(capability: bool, report: Option<ExecutionReport>) -> ReadyInfo {
    let capabilities = if capability {
        vec![EXECUTION_REPORT_CAPABILITY.to_owned()]
    } else {
        Vec::new()
    };
    let workspace = Some(nxa_wire::WorkspaceInfo {
        root: match report {
            Some(ExecutionReport::None) | None => None,
            Some(_) => Some("/workspace".to_owned()),
        },
        execution: Some(
            match report {
                Some(ExecutionReport::Container) => "container",
                Some(_) | None => "local",
            }
            .to_owned(),
        ),
        report: if capability { report } else { None },
    });
    ReadyInfo {
        protocol: 1,
        server: "nxa-headless/test".to_owned(),
        capabilities,
        limits: nxa_wire::Limits {
            max_frame_bytes: 1_048_576,
            max_pending_requests: 64,
            max_sessions: 8,
        },
        workspace,
    }
}

#[test]
fn session_execution_report_maps_resolved_configuration() {
    let default = config_with_mode(None, ExecutionMode::Local, Some("/workspace"), false);
    assert_eq!(
        effective_permission_mode(&default),
        Some(PermissionMode::Development)
    );
    assert_eq!(
        session_execution_report(&default),
        ExecutionReport::Development
    );
    assert_eq!(
        session_execution_report(&config_with_mode(
            None,
            ExecutionMode::Local,
            Some("/workspace"),
            true
        )),
        ExecutionReport::Strict
    );
    assert_eq!(
        session_execution_report(&config_with_mode(
            Some("unrestricted"),
            ExecutionMode::Local,
            Some("/workspace"),
            false
        )),
        ExecutionReport::Unrestricted
    );
    assert_eq!(
        session_execution_report(&config_with_mode(
            None,
            ExecutionMode::Container,
            Some("/workspace"),
            false
        )),
        ExecutionReport::Container
    );
    assert_eq!(
        session_execution_report(&config_with_mode(None, ExecutionMode::Local, None, false)),
        ExecutionReport::None
    );
}

#[test]
fn ready_execution_report_requires_capability_and_workspace_report() {
    let dev = ready(true, Some(ExecutionReport::Development));
    assert_eq!(
        ready_execution_report(&dev),
        Some(ExecutionReport::Development)
    );
    let old = ready(false, Some(ExecutionReport::Development));
    assert_eq!(ready_execution_report(&old), None);
    let missing = ready(true, None);
    assert_eq!(ready_execution_report(&missing), None);
}

#[test]
fn explicit_request_rejects_unknown_or_mismatched_child_report() {
    let explicit_dev = config_with_mode(
        Some("development"),
        ExecutionMode::Local,
        Some("/workspace"),
        false,
    );
    let matching = ready(true, Some(ExecutionReport::Development));
    assert_eq!(
        validate_ready_execution(&explicit_dev, false, &matching),
        Ok(Some(ExecutionReport::Development))
    );
    let mismatch = ready(true, Some(ExecutionReport::Strict));
    assert!(validate_ready_execution(&explicit_dev, false, &mismatch).is_err());
    let unknown = ready(false, None);
    assert!(validate_ready_execution(&explicit_dev, false, &unknown).is_err());

    let legacy = config_with_mode(None, ExecutionMode::Local, Some("/workspace"), false);
    assert_eq!(validate_ready_execution(&legacy, false, &unknown), Ok(None));
    assert!(validate_ready_execution(&legacy, true, &unknown).is_err());
    assert!(validate_ready_execution(&legacy, false, &mismatch).is_err());
}
