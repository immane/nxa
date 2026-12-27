//! Exercise the dispatched modes with only the installed multicall executable.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BINARY: &str = env!("CARGO_BIN_EXE_nxa");
static INSTALLATION_ID: AtomicUsize = AtomicUsize::new(0);

struct Installation {
    root: PathBuf,
    binary: PathBuf,
}

impl Installation {
    fn new() -> Self {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let root = std::env::temp_dir().join(format!(
            "nxa CLI {} {} {}",
            std::process::id(),
            nonce.as_nanos(),
            INSTALLATION_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let binary = root
            .join("install")
            .join(format!("nxa{}", std::env::consts::EXE_SUFFIX));
        fs::create_dir(&root).unwrap();
        let result = Self { root, binary };
        fs::create_dir(result.root.join("install")).unwrap();
        fs::create_dir(result.root.join("home")).unwrap();
        fs::copy(BINARY, &result.binary).unwrap();
        // Check the installed copy before starting any mock-provider or PTY
        // deadlines. macOS may spend minutes validating a newly copied binary.
        #[cfg(target_os = "macos")]
        {
            let version = result.command().arg("--version").output().unwrap();
            assert!(version.status.success(), "{version:?}");
            assert_eq!(
                version.stdout,
                concat!("nxa ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
            );
        }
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
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn maintenance_requires_confirmation_and_a_fresh_version() {
    use nxa_core::{
        ModelContextItem, RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore,
    };
    let install = Installation::new();
    let root = install.root.join("sessions");
    let id = SessionId::new("demo").unwrap();
    let store = nxa_session::DirectorySessionStore::open_unified(&root).unwrap();
    let mut writer = store.for_project("default").unwrap();
    writer
        .initialize_session(
            &SessionCheckpoint::new(id.clone(), STORE_FORMAT_REVISION, 0, vec![], "test").unwrap(),
        )
        .unwrap();
    writer
        .append_source_items(
            &id,
            &RunId::new("run").unwrap(),
            &[
                ModelContextItem::user_text("first").unwrap(),
                ModelContextItem::user_text("second").unwrap(),
            ],
        )
        .unwrap();
    let invoke = |args: &[&str], code: i32| {
        let output = install
            .command()
            .arg("sessions")
            .args(args)
            .arg("--store")
            .arg(&root)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let delete = |extra: &[&str], code| {
        invoke(
            &[&["delete-records", "demo", "--seq", "1"][..], extra].concat(),
            code,
        )
    };
    assert!(invoke(&["list", "--json"], 0).contains("demo"));
    delete(&["--dry-run"], 1);
    drop(writer);
    let lock = fs::read_dir(root.join("locks"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let index_lock = root.join("index.lock");
    let legacy_lock = root.join("session-store.lock");
    let migration_lock = root.with_file_name("sessions.migration.lock");
    let hidden = install.root.join("held-lock");
    let preview = store.delete_records(&id, &[1], None).unwrap();
    let version = preview["version"].as_str().unwrap();
    for path in [&index_lock, &legacy_lock, &migration_lock] {
        fs::rename(path, &hidden).unwrap();
        invoke(&["list", "--json"], 1);
        assert!(!path.exists());
        fs::rename(&hidden, path).unwrap();
    }
    fs::rename(&lock, &hidden).unwrap();
    assert!(invoke(&["list", "--json"], 0).contains("demo"));
    assert!(!lock.exists());
    invoke(&["records", "demo", "--json"], 1);
    assert!(!lock.exists());
    delete(&["--dry-run"], 1);
    assert!(!lock.exists());
    delete(&["--yes", "--if-version", version], 1);
    assert!(!lock.exists());
    let hidden_dir = install.root.join("held-directory");
    fs::rename(root.join("locks"), &hidden_dir).unwrap();
    invoke(&["records", "demo", "--json"], 1);
    assert!(!root.join("locks").exists());
    fs::rename(&hidden_dir, root.join("locks")).unwrap();
    fs::rename(&hidden, &lock).unwrap();
    assert!(invoke(&["records", "demo", "--json", "--limit", "1"], 0).contains(version));
    assert!(delete(&["--dry-run"], 0).contains(version));
    delete(&[], 1);
    delete(&["--yes"], 2);
    delete(&["--yes", "--if-version", version], 0);
    assert!(lock.is_file());
    assert!(index_lock.is_file());
    delete(&["--yes", "--if-version", version], 1);
    let records = invoke(&["records", "demo", "--json"], 0);
    assert!(!records.contains("first"));
    assert!(records.contains("second"));
}

#[test]
fn cli_help_version_and_invalid_dispatch() {
    let install = Installation::new();
    let help = install.command().arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("run PROMPT"));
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
fn headless_rejects_scripted_tasks_and_preserves_stdio_framing() {
    let install = Installation::new();
    let one_shot = install
        .command()
        .args(["headless", "deny: multicall fixture"])
        .output()
        .unwrap();
    assert_eq!(one_shot.status.code(), Some(2), "{one_shot:?}");
    assert!(one_shot.stdout.is_empty());
    assert!(String::from_utf8_lossy(&one_shot.stderr).contains("nxa run"));
    let scripted = install
        .command()
        .args(["headless", "--stdio", "--scripted-provider"])
        .output()
        .unwrap();
    assert_eq!(scripted.status.code(), Some(2));
    assert!(scripted.stdout.is_empty());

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
fn live_one_shot_validates_arguments_and_requires_a_model() {
    let install = Installation::new();
    let help = install.command().args(["run", "--help"]).output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage: nxa run"));
    for args in [
        &["run"][..],
        &["run", "  "],
        &["run", "--unknown"],
        &["run", "one", "two"],
    ] {
        let output = install.command().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty());
    }
    let absent = install
        .command()
        .args(["run", "Hello, world!"])
        .output()
        .unwrap();
    assert_eq!(absent.status.code(), Some(1), "{absent:?}");
    assert!(absent.stdout.is_empty());
    assert!(String::from_utf8_lossy(&absent.stderr).contains("no model configured"));
}

fn live_one_shot_with_fixture(status: &str, response: &str) -> Output {
    let install = Installation::new();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = install.root.join("home").join("fixture.json");
    let document = format!(
        r#"{{
  "revision": 2,
  "providers": [
    {{"id":"other","display_name":"Other","adapter":"direct","protocol":"chat_completions",
      "endpoint":"http://127.0.0.1:1/v1","credential":{{"env":"NXA_UNUSED_TEST_KEY"}},
      "default_model":"other-model"}},
    {{"id":"fixture","display_name":"Fixture","adapter":"direct","protocol":"chat_completions",
      "endpoint":"http://{}/v1","credential":{{"env":"NXA_ONE_SHOT_TEST_KEY"}},
      "default_model":"fixture-model"}}
  ],
  "models": [
    {{"id":"other-model","provider":"other","name":"other-model"}},
    {{"id":"fixture-model","provider":"fixture","name":"fixture-model"}}
  ],
  "favourites":["other-model"],
  "recent":["fixture-model"]
}}"#,
        listener.local_addr().unwrap()
    );
    fs::write(&config, &document).unwrap();
    let wire = format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{response}",
        response.len()
    );
    let fixture = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("fixture did not receive the run: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = BufReader::new(&mut stream);
        let mut line = String::new();
        request.read_line(&mut line).unwrap();
        assert_eq!(line, "POST /v1/chat/completions HTTP/1.1\r\n");
        let mut length = None;
        loop {
            line.clear();
            assert_ne!(request.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
                length = Some(value.trim().parse::<usize>().unwrap());
            }
        }
        let length = length.expect("request content length");
        assert!(length < 64 * 1024);
        let mut body = vec![0; length];
        request.read_exact(&mut body).unwrap();
        let body = String::from_utf8(body).unwrap();
        assert!(body.contains(r#""model":"fixture-model""#), "{body}");
        assert!(body.contains(r#""content":"-hello world""#), "{body}");
        assert!(!body.contains(r#""tools""#), "{body}");
        stream.write_all(wire.as_bytes()).unwrap();
    });
    let output = install
        .command()
        .args(["run", "--", "-hello world"])
        .env("NXA_CONFIG", &config)
        .env("NXA_ONE_SHOT_TEST_KEY", "fixture-credential")
        .output()
        .unwrap();
    fixture.join().unwrap();
    assert_eq!(fs::read_to_string(&config).unwrap(), document);
    assert_eq!(fs::read_dir(config.parent().unwrap()).unwrap().count(), 1);
    output
}

#[test]
fn live_one_shot_prints_only_the_reply_from_the_default_model() {
    let output = live_one_shot_with_fixture(
        "200 OK",
        concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello, \"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"world!\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        ),
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"Hello, world!\n");
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(!diagnostics.contains("nxa run:"), "{output:?}");
    assert!(!diagnostics.contains("fixture-credential"), "{output:?}");
}

#[test]
fn live_one_shot_reports_provider_failure_without_stdout() {
    // 400 is terminal, so this test needs exactly one request.
    let output = live_one_shot_with_fixture("400 Bad Request", "private upstream response");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("nxa run:"), "{error}");
    assert!(!error.contains("private upstream response"), "{error}");
    assert!(!error.contains("fixture-credential"), "{error}");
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
