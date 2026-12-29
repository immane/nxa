#![forbid(unsafe_code)]
//! Standalone Unix Server startup workspace resolution over the real binary.

use super::tools_real::round_trip;
use serde_json::json;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

const WAIT: std::time::Duration = std::time::Duration::from_secs(10);
const AUTH_ENV: &str = "NXA_STARTUP_WORKSPACE_TEST_TOKEN";
const READY: &str = "nxa-server: embedded web client at http://127.0.0.1:";

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    workspace: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let root = temp.join(format!("nxa-ws-{label}-{}", std::process::id()));
        let home = root.join("home");
        let workspace = home.join("nxa-workspace");
        std::fs::create_dir(&root).expect("unique fixture");
        let fixture = Self {
            root,
            home,
            workspace,
        };
        std::fs::create_dir(&fixture.home).unwrap();
        std::fs::write(fixture.root.join("base.jsonc"), r#"{"revision":1}"#).unwrap();
        let config = fixture.root.join("config.json");
        nxa_config::save(&nxa_config::UserConfig::default_config(), &config).unwrap();
        fixture
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn base_with_root(f: &Fixture, root: &Path) {
    let doc = json!({"revision":1,"defaults":{"launch":{"tools_root": root.to_str().unwrap()}}});
    std::fs::write(f.root.join("base.jsonc"), doc.to_string()).unwrap();
}

fn command(f: &Fixture, auth: bool, extra: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_nxa-server"));
    cmd.current_dir(&f.root).args(["--port", "0"]).args(extra);
    cmd.env("HOME", &f.home).env("TMPDIR", &f.root);
    cmd.env("XDG_CONFIG_HOME", f.home.join(".config"));
    cmd.env("NXA_CONFIG", f.root.join("config.json"));
    cmd.env("NXA_BASE_CONFIG", f.root.join("base.jsonc"));
    cmd.env_remove("NXA_DESKTOP_LAUNCHER");
    cmd.env_remove(AUTH_ENV);
    if auth {
        cmd.args(["--tools", "real", "--auth-token-env", AUTH_ENV]);
        cmd.env(AUTH_ENV, "a".repeat(64));
    }
    cmd
}

struct Server(Child, u16);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(mut cmd: Command) -> Server {
    cmd.stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (ready, wait) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let found = line.strip_prefix(READY).and_then(|s| s.strip_suffix('/'));
            if let Some(port) = found.and_then(|p| p.parse().ok()) {
                let _ = ready.try_send(port);
            }
        }
    });
    let mut server = Server(child, 0);
    server.1 = wait.recv_timeout(WAIT).expect("server ready");
    server
}

fn run(mut cmd: Command) -> Output {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    for _ in 0..1000 {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = child.kill();
    let output = child.wait_with_output().unwrap();
    panic!("process did not exit: {output:?}");
}

fn assert_default(port: u16, expected: &Path) {
    let auth = "a".repeat(64);
    let request = format!(
        "GET /projects HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nauthorization: Bearer {auth}\r\n\r\n"
    );
    let (status, body) = round_trip(port, &request);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["default"]["id"], "default", "{body}");
    let actual = body["default"]["path"].as_str().expect("default path");
    let expected = std::fs::canonicalize(expected).unwrap();
    assert_eq!(actual, expected.to_str().unwrap());
}

#[test]
fn real_tools_create_and_reuse_home_workspace_instead_of_cwd() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new("reuse");
    let server = start(command(&f, true, &[]));
    assert_eq!(
        f.workspace.metadata().unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_default(server.1, &f.workspace);
    let marker = f.workspace.join("keep");
    std::fs::write(&marker, b"keep").unwrap();
    drop(server);
    let mut desktop = command(&f, true, &[]);
    desktop.env("NXA_DESKTOP_LAUNCHER", "1");
    let server = start(desktop);
    assert_default(server.1, &f.workspace);
    assert_eq!(std::fs::read(&marker).unwrap(), b"keep");
}

#[test]
fn tools_root_precedence_and_explicit_failures() {
    let f = Fixture::new("roots");
    let (configured, cli) = (f.root.join("configured"), f.root.join("cli"));
    std::fs::create_dir(&configured).unwrap();
    std::fs::create_dir(&cli).unwrap();
    base_with_root(&f, &configured);
    let server = start(command(&f, true, &[]));
    assert_default(server.1, &configured);
    drop(server);
    let cli_s = cli.to_str().unwrap();
    let server = start(command(&f, true, &["--tools-root", cli_s]));
    assert_default(server.1, &cli);
    drop(server);
    assert!(!f.workspace.exists());
    let missing_cli = f.root.join("missing-cli");
    let missing_s = missing_cli.to_str().unwrap();
    assert!(
        !run(command(&f, true, &["--tools-root", missing_s]))
            .status
            .success()
    );
    let missing_config = f.root.join("missing-configured");
    base_with_root(&f, &missing_config);
    assert!(!run(command(&f, true, &[])).status.success());
    assert!(!missing_cli.exists() && !missing_config.exists() && !f.workspace.exists());
}

#[test]
fn non_serving_startups_do_not_create_default_workspace() {
    let f = Fixture::new("no-create");
    let output = run(command(&f, false, &["--tools", "real"]));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--auth-token-env"));
    assert!(!output.status.success());
    let mut invalid = command(&f, true, &[]);
    invalid.env(AUTH_ENV, "invalid");
    assert!(!run(invalid).status.success());
    assert!(!f.workspace.exists());
    let server = start(command(&f, false, &["--tools", "fake"]));
    assert!(!f.workspace.exists());
    drop(server);
    let output = run(command(&f, true, &["--check-config"]));
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b"Configuration is valid.\n");
    assert!(!f.workspace.exists());
}

#[test]
fn default_workspace_symlink_or_file_is_refused_without_writing_through() {
    let f = Fixture::new("symlink");
    let target = f.root.join("target");
    std::fs::create_dir(&target).unwrap();
    let sentinel = target.join("sentinel");
    std::fs::write(&sentinel, b"untouched").unwrap();
    std::os::unix::fs::symlink(&target, &f.workspace).unwrap();
    assert!(!run(command(&f, true, &[])).status.success());
    assert_eq!(std::fs::read(&sentinel).unwrap(), b"untouched");
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 1);
    let link = std::fs::symlink_metadata(&f.workspace).unwrap();
    assert!(link.file_type().is_symlink());
    let f = Fixture::new("file");
    std::fs::write(&f.workspace, b"not a directory").unwrap();
    assert!(!run(command(&f, true, &[])).status.success());
    assert_eq!(std::fs::read(&f.workspace).unwrap(), b"not a directory");
}
