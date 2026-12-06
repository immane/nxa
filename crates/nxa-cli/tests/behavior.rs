//! Exercise the dispatched modes with only the installed multicall executable.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const BINARY: &str = env!("CARGO_BIN_EXE_nxa");

struct Installation {
    root: PathBuf,
    binary: PathBuf,
}

impl Installation {
    fn new() -> Self {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let root = std::env::temp_dir().join(format!(
            "nxa CLI {} {}",
            std::process::id(),
            nonce.as_nanos()
        ));
        let binary = root
            .join("install")
            .join(format!("nxa{}", std::env::consts::EXE_SUFFIX));
        fs::create_dir(&root).unwrap();
        let result = Self { root, binary };
        fs::create_dir(result.root.join("install")).unwrap();
        fs::create_dir(result.root.join("home")).unwrap();
        fs::copy(BINARY, &result.binary).unwrap();
        result
    }

    fn command(&self) -> Command {
        let home = self.root.join("home");
        let mut command = Command::new(&self.binary);
        command
            .current_dir(&self.root)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &home)
            .env("XDG_STATE_HOME", &home)
            .env("XDG_DATA_HOME", &home)
            .env("APPDATA", &home)
            .env("LOCALAPPDATA", &home)
            .env_remove("NXA_CONFIG");
        command
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn cli_help_version_and_invalid_dispatch() {
    let install = Installation::new();
    let help = install.command().arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("tui|server|headless"));
    let bare = install.command().stdin(Stdio::null()).output().unwrap();
    assert!(bare.status.success());
    assert_eq!(bare.stdout, help.stdout);
    let version = install.command().arg("--version").output().unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        concat!("nxa ", env!("CARGO_PKG_VERSION"))
    );
    let invalid = install.command().arg("unknown").output().unwrap();
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
}

#[cfg(unix)]
#[test]
fn config_uses_its_bundle_wizard_and_validator_through_a_shell_link() {
    let install = Installation::new();
    let missing = install
        .command()
        .args(["config", "--help"])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(127), "{missing:?}");
    fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/config.sh"),
        install.binary.with_file_name("nxa-config-multicall"),
    )
    .unwrap();
    let link = install.root.join("nxa");
    std::os::unix::fs::symlink(&install.binary, &link).unwrap();
    let config = install.root.join("home").join("config.json");
    let mut child = Command::new(link)
        .args(["config", "provider"])
        .env("HOME", install.root.join("home"))
        .env("XDG_CONFIG_HOME", install.root.join("home"))
        .env("NXA_CONFIG", &config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"p\nProvider\ndirect\nchat_completions\nhttps://example.com\nenv\nNXA_TEST_KEY\nx\n1000\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        fs::read_to_string(config)
            .unwrap()
            .contains("\"id\": \"p\"")
    );
}

#[test]
fn server_validation_and_authentication_keep_their_contract() {
    let install = Installation::new();
    let valid = install
        .command()
        .args(["server", "--check-config"])
        .output()
        .unwrap();
    assert!(valid.status.success(), "{valid:?}");
    assert!(String::from_utf8_lossy(&valid.stdout).contains("Configuration is valid."));
    let unauthenticated = install
        .command()
        .args(["server", "--port", "0", "--tools", "real"])
        .output()
        .unwrap();
    assert_eq!(
        unauthenticated.status.code(),
        Some(1),
        "{unauthenticated:?}"
    );
    assert!(String::from_utf8_lossy(&unauthenticated.stderr).contains("require --auth-token-env"));
}

#[test]
fn headless_preserves_scripted_exit_codes_and_stdio_framing() {
    let install = Installation::new();
    let one_shot = install
        .command()
        .args(["headless", "deny: multicall fixture"])
        .output()
        .unwrap();
    assert_eq!(one_shot.status.code(), Some(3), "{one_shot:?}");
    let out = String::from_utf8(one_shot.stdout).unwrap();
    assert!(!out.is_empty() && out.lines().all(|line| line.starts_with("rev=m0-test-1 ")));
    assert!(String::from_utf8_lossy(&one_shot.stderr).contains("FAKE"));

    let mut child = install
        .command()
        .args(["headless", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"v\":1,\"kind\":\"hello\",\"protocol\":{\"min\":1,\"max\":1},\"client\":\"nxa-cli-test\"}\n")
        .unwrap();
    let stdio = child.wait_with_output().unwrap();
    assert!(stdio.status.success(), "{stdio:?}");
    assert!(String::from_utf8_lossy(&stdio.stdout).contains("\"kind\":\"ready\""));
    assert!(!String::from_utf8_lossy(&stdio.stderr).contains("FAKE"));
}

#[test]
fn multicall_tui_never_accepts_the_in_process_backend() {
    let install = Installation::new();
    let rejected = install
        .command()
        .args(["tui", "--backend", "in-process", "--check-config"])
        .output()
        .unwrap();
    assert_eq!(rejected.status.code(), Some(2), "{rejected:?}");
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("Usage: nxa tui"));
}

#[cfg(unix)]
#[test]
fn installed_tui_streams_and_quits_with_no_sibling_headless() {
    let install = Installation::new();
    let status = Command::new("python3")
        .arg("-B")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../nxa-tui/tests/input_pressure.py"
        ))
        .arg(&install.binary)
        .arg("--multicall")
        .current_dir(&install.root)
        .status()
        .expect("python3 is required for the Unix PTY fixture");
    assert!(status.success());
}

#[cfg(unix)]
#[test]
fn installed_tui_passes_the_stage3_fixtures_with_no_sibling_headless() {
    let install = Installation::new();
    let status = Command::new("python3")
        .arg("-B")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../nxa-tui/tests/stage3_parity.py"
        ))
        .arg(&install.binary)
        .arg("--multicall")
        .current_dir(&install.root)
        .status()
        .expect("python3 is required for the Unix Stage 3 parity fixture");
    assert!(status.success());
}
