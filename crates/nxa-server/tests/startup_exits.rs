#![forbid(unsafe_code)]

//! Startup failure exits over the real binary: configuration validation,
//! invalid operational settings, container selection, a locked session store,
//! and a port already in use.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fixture {
    directory: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "nxa-server-startup-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        Self { directory }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }

    fn valid_config(&self) -> PathBuf {
        let path = self.path("config.json");
        std::fs::write(&path, nxa_config::UserConfig::default_config().to_json()).unwrap();
        path
    }

    fn base_config(&self, contents: &str) -> PathBuf {
        let path = self.path("base.jsonc");
        std::fs::write(&path, contents).unwrap();
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn run(config: &Path, base: &Path, extra: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nxa-server"));
    command
        .arg("--config")
        .arg(config)
        .arg("--base-config")
        .arg(base)
        .args(extra)
        .env_remove("NXA_CONFIG")
        .env_remove("NXA_BASE_CONFIG")
        .env_remove("NXA_DESKTOP_LAUNCHER")
        .env_remove("NXA_WINDOWS_DESKTOP_HANDOFF");
    command.output().unwrap()
}

#[test]
fn check_config_reports_success_on_stdout() {
    let fixture = Fixture::new("check-valid");
    let config = fixture.valid_config();
    let base = fixture.base_config(r#"{"revision":1}"#);
    let output = run(&config, &base, &["--check-config"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b"Configuration is valid.\n");
    assert!(output.stderr.is_empty());
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn permission_mode_is_resolved_before_checks_or_effective_printing() {
    let fixture = Fixture::new("mode-report");
    let config = fixture.valid_config();
    let base = fixture
        .base_config(r#"{"revision":1,"defaults":{"tools":{"permission_mode":"unrestricted"}}}"#);
    let root = fixture.directory.to_str().unwrap();
    for flag in ["--check-config", "--print-effective-config"] {
        let output = run(
            &config,
            &base,
            &[
                "--tools",
                "real",
                "--tools-root",
                root,
                "--strict-tools",
                flag,
            ],
        );
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(
            output.stderr,
            b"nxa-server: permission mode conflicts with strict tools\n"
        );
    }
    let output = run(
        &config,
        &base,
        &[
            "--tools",
            "real",
            "--tools-root",
            root,
            "--print-effective-config",
        ],
    );
    assert!(output.status.success(), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["execution"],
        serde_json::json!({"backend":"local","permission_mode":"unrestricted"})
    );
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn mixed_legacy_strict_active_layers_resolve_default_and_operator_modes() {
    let fixture = Fixture::new("mixed-legacy-strict");
    let config = fixture.valid_config();
    let base = fixture.base_config(r#"{"revision":1,"defaults":{"launch":{"strict_tools":true}}}"#);
    let overlay = fixture.path("overlay.jsonc");
    std::fs::write(
        &overlay,
        r#"{"revision":1,"profiles":{"server":{"launch":{"strict_tools":false}}}}"#,
    )
    .unwrap();
    let overlay = overlay.to_str().unwrap();
    let root = fixture.directory.to_str().unwrap();
    let invoke = |extra: &[&str]| {
        let mut args = vec![
            "--config-overlay",
            overlay,
            "--tools",
            "real",
            "--tools-root",
            root,
        ];
        args.extend_from_slice(extra);
        run(&config, &base, &args)
    };

    let output = invoke(&["--print-effective-config"]);
    assert!(output.status.success(), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["execution"],
        serde_json::json!({"backend":"local","permission_mode":"development"})
    );

    for flag in ["--check-config", "--print-effective-config"] {
        for mode in ["development", "unrestricted"] {
            let output = invoke(&["--network", "enabled", "--permission-mode", mode, flag]);
            assert_eq!(output.status.code(), Some(2), "{output:?}");
            assert!(output.stdout.is_empty());
            assert_eq!(
                output.stderr,
                b"nxa-server: permission mode conflicts with strict tools\n"
            );
        }
    }

    let output = invoke(&["--permission-mode", "strict", "--print-effective-config"]);
    assert!(output.status.success(), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["execution"],
        serde_json::json!({"backend":"local","permission_mode":"strict"})
    );
}

#[test]
fn invalid_configuration_reports_the_path_and_exits_one() {
    let fixture = Fixture::new("check-invalid");
    let config = fixture.path("config.json");
    std::fs::write(&config, "not-json").unwrap();
    let base = fixture.base_config(r#"{"revision":1}"#);
    let output = run(&config, &base, &["--check-config"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        format!(
            "nxa-server: [config] configuration is invalid ({})\n",
            config.display()
        )
    );
}

#[test]
fn invalid_operational_settings_exit_two() {
    let fixture = Fixture::new("settings");
    let config = fixture.valid_config();
    let base = fixture
        .base_config(r#"{"revision":1,"defaults":{"runtime":{"max_tool_calls_per_run":0}}}"#);
    let output = run(&config, &base, &[]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "nxa-server: invalid operational settings ([config] runtime settings are invalid)\n"
    );
}

#[test]
fn legacy_fake_tools_flag_exits_two_with_migration_message() {
    let fixture = Fixture::new("legacy-fake-flag");
    let config = fixture.valid_config();
    let base = fixture.base_config(r#"{"revision":1}"#);
    let output = run(&config, &base, &["--tools", "fake"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "nxa-server: obsolete tool mode; use --tools none\n"
    );
}

#[test]
fn legacy_fake_server_tools_settings_exit_two_with_migration_message() {
    let fixture = Fixture::new("legacy-fake-settings");
    let config = fixture.valid_config();
    let base =
        fixture.base_config(r#"{"revision":1,"defaults":{"launch":{"server_tools":"fake"}}}"#);
    let output = run(&config, &base, &[]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "nxa-server: invalid operational settings ([config] server_tools fake was removed; use none)\n"
    );
}

#[test]
fn explicit_none_tools_check_config_succeeds_without_workspace() {
    let fixture = Fixture::new("tools-none-check");
    let config = fixture.valid_config();
    let base =
        fixture.base_config(r#"{"revision":1,"defaults":{"launch":{"server_tools":"none"}}}"#);
    let output = run(&config, &base, &["--tools", "none", "--check-config"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b"Configuration is valid.\n");
    assert!(output.stderr.is_empty());
}

#[cfg(feature = "container")]
#[test]
fn container_image_without_a_sha256_digest_exits_two() {
    let fixture = Fixture::new("container-digest");
    let config = fixture.valid_config();
    let base = fixture.base_config(r#"{"revision":1}"#);
    let output = run(
        &config,
        &base,
        &[
            "--tools",
            "real",
            "--execution",
            "container",
            "--gateway-image",
            "gateway:latest",
            "--container-image",
            "worker@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "nxa-server: container images must use immutable sha256 digests\n"
    );
}

#[cfg(unix)]
#[test]
fn a_locked_session_store_exits_one() {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    let fixture = Fixture::new("locked-store");
    let config = fixture.valid_config();
    let base = fixture.base_config(r#"{"revision":1}"#);
    let store = fixture.path("store");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&store)
        .unwrap();
    let lock_path = store.join("session-store.lock");
    let synthetic = b"synthetic writer lock\n";
    let mut owner = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&lock_path)
        .unwrap();
    owner.write_all(synthetic).unwrap();
    owner.sync_all().unwrap();
    owner.lock().unwrap();
    let output = run(
        &config,
        &base,
        &["--session-store", store.to_str().unwrap()],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "nxa-server: cannot open session store (session store already has a writer)\n"
    );
    assert_eq!(std::fs::read(&lock_path).unwrap(), synthetic);
    assert_eq!(std::fs::read_dir(&store).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn a_legacy_session_store_exits_one_without_disclosing_its_path() {
    use std::os::unix::fs::DirBuilderExt;

    let fixture = Fixture::new("legacy-store");
    let config = fixture.valid_config();
    let base = fixture.base_config(r#"{"revision":1}"#);
    let store = fixture.path("store");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&store)
        .unwrap();
    let marker = store.join("session-store.json");
    let sentinel = b"legacy store marker\n";
    std::fs::write(&marker, sentinel).unwrap();
    // If validation regresses, fail at bind instead of starting a live server.
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let output = run(
        &config,
        &base,
        &["--session-store", store.to_str().unwrap(), "--port", &port],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        stderr,
        "nxa-server: cannot open session store (unsupported session store layout; back up and reset the store)\n"
    );
    assert_eq!(std::fs::read(&marker).unwrap(), sentinel);
}

#[test]
fn an_occupied_port_exits_one() {
    let fixture = Fixture::new("occupied-port");
    let config = fixture.valid_config();
    let base = fixture.base_config(r#"{"revision":1}"#);
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let output = run(&config, &base, &["--port", &port.to_string()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.starts_with(&format!("nxa-server: cannot bind 127.0.0.1:{port} (")),
        "{stderr}"
    );
    assert!(stderr.ends_with(")\n"), "{stderr}");
}
