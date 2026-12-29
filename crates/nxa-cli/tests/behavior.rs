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
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        {
            fs::create_dir_all(result.root.join(r"profile\AppData\Local")).unwrap();
            fs::create_dir_all(result.root.join(r"profile\AppData\Roaming")).unwrap();
        }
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
            .env_remove("NXA_CONFIG");
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        command
            .env("USERPROFILE", self.root.join("profile"))
            .env("LOCALAPPDATA", self.root.join(r"profile\AppData\Local"))
            .env("APPDATA", self.root.join(r"profile\AppData\Roaming"));
        #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
        command.env("APPDATA", &home).env("LOCALAPPDATA", &home);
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
    use std::os::unix::fs::PermissionsExt;
    let install = Installation::new();
    let root = install.root.join("sessions");
    let obsolete_lock = root.with_file_name("sessions.migration.lock");
    assert!(!obsolete_lock.exists());
    let id = SessionId::new("demo").unwrap();
    let store = nxa_session::DirectorySessionStore::open_unified(&root).unwrap();
    assert!(!obsolete_lock.exists());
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
    let obsolete_bytes = b"obsolete migration lock\n";
    let mut obsolete = fs::File::create(&obsolete_lock).unwrap();
    obsolete.write_all(obsolete_bytes).unwrap();
    fs::set_permissions(&obsolete_lock, fs::Permissions::from_mode(0o600)).unwrap();
    obsolete.try_lock().unwrap();
    let lock = fs::read_dir(root.join("locks"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let index_lock = root.join("index.lock");
    let store_lock = root.join("session-store.lock");
    let hidden = install.root.join("held-lock");
    let preview = store.delete_records(&id, &[1], None).unwrap();
    let version = preview["version"].as_str().unwrap();
    for path in [&index_lock, &store_lock] {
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
    let marker = root.with_file_name("sessions.migration.json");
    let marker_bytes = b"pending legacy migration\n";
    fs::write(&marker, marker_bytes).unwrap();
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
    invoke(&["list", "--json"], 1);
    delete(&["--dry-run"], 1);
    delete(&["--yes", "--if-version", version], 1);
    assert_eq!(fs::read(&marker).unwrap(), marker_bytes);
    fs::remove_file(&marker).unwrap();
    delete(&["--yes", "--if-version", version], 0);
    assert!(lock.is_file());
    assert!(index_lock.is_file());
    assert!(store_lock.is_file());
    assert_eq!(fs::read(&obsolete_lock).unwrap(), obsolete_bytes);
    drop(obsolete);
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
    #[cfg(target_os = "windows")]
    let tools_args = ["--tools", "real", "--strict-tools"];
    #[cfg(not(target_os = "windows"))]
    let tools_args = ["--tools", "real"];
    let unauthenticated = install
        .command()
        .args(["server", "--port", "0"])
        .args(tools_args)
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

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
struct MockProvider {
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    join: Option<thread::JoinHandle<usize>>,
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
impl MockProvider {
    fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_stop = std::sync::Arc::clone(&stop);
        let join = thread::spawn(move || {
            let mut served = 0usize;
            while !worker_stop.load(Ordering::SeqCst) {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && head.len() < 65_536 {
                    if stream.read_exact(&mut byte).is_err() {
                        break;
                    }
                    head.push(byte[0]);
                }
                let length = String::from_utf8_lossy(&head)
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                let mut body = vec![0u8; length.min(1_048_576)];
                let _ = stream.read_exact(&mut body);
                served += 1;
                let reply_body = format!(
                    r#"{{"choices":[{{"message":{{"role":"assistant","content":"mock reply {served}"}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":2,"completion_tokens":2}}}}"#
                );
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    reply_body.len(),
                    reply_body
                );
                let _ = stream.write_all(response.as_bytes());
            }
            served
        });
        Self {
            port,
            stop,
            join: Some(join),
        }
    }

    fn config(&self, credential_env: &str) -> String {
        format!(
            r#"{{"revision":2,"providers":[{{"id":"mock","display_name":"Mock","adapter":"direct","protocol":"chat_completions","endpoint":"http://127.0.0.1:{}/v1","credential":{{"env":"{credential_env}"}},"default_model":"mock-model"}}],"models":[{{"id":"m","provider":"mock","name":"mock-model"}}],"favourites":[],"recent":[]}}"#,
            self.port
        )
    }

    fn finish(mut self) -> usize {
        self.stop.store(true, Ordering::SeqCst);
        self.join.take().unwrap().join().unwrap()
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn http_request(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &str,
) -> std::io::Result<(u16, String)> {
    use std::io::Read;
    let mut stream = std::net::TcpStream::connect_timeout(
        &([127, 0, 0, 1], port).into(),
        Duration::from_secs(10),
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n",
        body.len()
    )?;
    if let Some(token) = token {
        write!(stream, "Authorization: Bearer {token}\r\n")?;
    }
    write!(stream, "\r\n{body}")?;
    let mut text = String::new();
    stream.read_to_string(&mut text)?;
    let (headers, body) = text.split_once("\r\n\r\n").expect("HTTP response framing");
    let status = headers
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    Ok((status, body.to_owned()))
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
const CLI_HTTP_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn spawn_cli_server(
    install: &Installation,
    config: &std::path::Path,
    project: &std::path::Path,
) -> (std::process::Child, u16) {
    let mut child = install
        .command()
        .args(["server", "--port", "0", "--config"])
        .arg(config)
        .args([
            "--history-default",
            "--tools",
            "real",
            "--strict-tools",
            "--tools-root",
        ])
        .arg(project)
        .args(["--auth-token-env", "NXA_CLI_HTTP_TOKEN"])
        .env("NXA_CLI_HTTP_TOKEN", CLI_HTTP_TOKEN)
        .env("NXA_CLI_KEY", "synthetic")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let (send, receive) = std::sync::mpsc::channel::<u16>();
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Some(port) = line
                .strip_prefix("nxa-server: embedded web client at http://127.0.0.1:")
                .and_then(|suffix| suffix.strip_suffix('/'))
                .and_then(|port| port.parse::<u16>().ok())
            {
                let _ = send.send(port);
            }
        }
    });
    let port = receive
        .recv_timeout(Duration::from_secs(15))
        .expect("server ready line");
    (child, port)
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn snapshot_tree(root: &std::path::Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn walk(root: &std::path::Path, path: &std::path::Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        let mut entries: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for entry in entries {
            let relative = entry.strip_prefix(root).unwrap().to_owned();
            if entry.is_dir() {
                out.push((relative, Vec::new()));
                walk(root, &entry, out);
            } else {
                out.push((relative, fs::read(&entry).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    if root.is_dir() {
        walk(root, root, &mut out);
    }
    out
}

#[test]
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn windows_tui_rejects_local_and_custom_session_sources() {
    let install = Installation::new();
    let prefs = install.root.join("tui-preferences.json");
    for (body, expected) in [
        (
            r#"{"revision":1,"session":{"source":"local"}}"#,
            "session.source = local is unsupported",
        ),
        (
            r#"{"revision":1,"session":{"source":"shared","shared_store":"shared"}}"#,
            "Windows session history is bound to the selected checkout",
        ),
        (
            r#"{"revision":1,"session":{"source":"shared","shared_projects":"projects.json"}}"#,
            "Windows session history is bound to the selected checkout",
        ),
        (
            r#"{"revision":1,"session":{"source":"shared","shared_default_project":"checkout"}}"#,
            "Windows session history is bound to the selected checkout",
        ),
    ] {
        fs::write(&prefs, body).unwrap();
        let output = install
            .command()
            .arg("tui")
            .env("NXA_TUI_CONFIG", &prefs)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{body}: {output:?}");
        assert!(output.stdout.is_empty(), "{body}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected), "{body}: {stderr}");
    }
}

#[test]
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn windows_installed_tui_restores_and_continues_shared_checkout_history() {
    let status = Command::new("python")
        .arg("-B")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/windows_tui_continuity.py"
        ))
        .arg(env!("CARGO_BIN_EXE_nxa"))
        .status()
        .expect("python is required for the Windows ConPTY TUI fixture");
    assert!(status.success());
}

#[test]
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn windows_sessions_maintenance_is_read_only_for_inspection_and_rejects_stale_tokens() {
    let install = Installation::new();
    let project = install.root.join("checkout 空 格");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("note.txt"), b"synthetic project input").unwrap();
    let provider = MockProvider::start();
    let config = install.root.join("config.json");
    fs::write(&config, provider.config("NXA_CLI_MAINT_KEY")).unwrap();
    let mut seed = install
        .command()
        .args(["headless", "--stdio", "--config"])
        .arg(&config)
        .args(["--history-default", "--strict-tools", "--tools-root"])
        .arg(&project)
        .env("NXA_CLI_MAINT_KEY", "synthetic")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = seed.stdin.take().unwrap();
    let stdout = seed.stdout.take().unwrap();
    let (lines_tx, lines_rx) = std::sync::mpsc::channel::<String>();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if lines_tx.send(line).is_err() {
                break;
            }
        }
    });
    let send = |stdin: &mut std::process::ChildStdin, line: &str| {
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    };
    let wait = |predicate: &dyn Fn(&str) -> bool| -> String {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let line = lines_rx
                .recv_timeout(remaining)
                .unwrap_or_else(|_| panic!("timed out waiting for headless frame"));
            if predicate(&line) {
                return line;
            }
        }
    };
    let field = |line: &str, prefix: &str| -> Option<String> {
        let start = line.find(prefix)? + prefix.len();
        let rest = &line[start..];
        let end = rest.find('"')?;
        Some(rest[..end].to_owned())
    };
    send(
        &mut stdin,
        r#"{"v":1,"kind":"hello","protocol":{"min":1,"max":1},"client":"cli-maintenance"}"#,
    );
    let ready = wait(&|line| line.contains("\"kind\":\"ready\""));
    assert!(ready.contains("\"history\""), "{ready}");
    send(
        &mut stdin,
        r#"{"v":1,"kind":"request","id":"c","op":"session.create","request":"rc","model":"m"}"#,
    );
    let created = wait(&|line| line.contains("\"id\":\"c\""));
    assert!(created.contains("\"reply\":\"accepted\""), "{created}");
    let session = field(&created, "\"session\":\"").expect("session id");
    for (submit_id, input) in [("s1", "first record"), ("s2", "second record")] {
        send(
            &mut stdin,
            &format!(
                r#"{{"v":1,"kind":"request","id":"{submit_id}","op":"submit","session":"{session}","request":"r-{submit_id}","input":"{input}","profile":"stdio-test","model":"m"}}"#
            ),
        );
        let reply = wait(&|line| line.contains(&format!("\"id\":\"{submit_id}\"")));
        assert!(reply.contains("\"reply\":\"accepted\""), "{reply}");
        let run = field(&reply, "\"run\":\"").expect("run id");
        wait(&|line| line.contains("\"type\":\"run-finished\"") && line.contains(&run));
    }
    drop(stdin);
    assert!(seed.wait().unwrap().success());
    reader.join().unwrap();
    let served = provider.finish();
    assert_eq!(served, 2, "two submits should reach the mock provider");

    let history_root = install.root.join(r"profile\AppData\Local\nxa");
    assert!(history_root.is_dir(), "managed history root missing");
    let before = snapshot_tree(&history_root);
    let invoke = |args: &[&str], code: i32| {
        let output = install
            .command()
            .arg("sessions")
            .args(args)
            .arg("--project")
            .arg(&project)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let listed = invoke(&["list", "--json", "--limit", "10"], 0);
    assert!(
        listed.contains(&format!("\"session\":\"{session}\"")),
        "{listed}"
    );
    assert!(listed.contains("\"project\":\"default\""), "{listed}");
    let records = invoke(&["records", &session, "--json", "--limit", "10"], 0);
    assert!(records.contains("\"sequence\":1"), "{records}");
    assert!(records.contains("\"sequence\":2"), "{records}");
    let version = field(&records, "\"version\":\"").expect("version");
    assert!(
        version.split(':').count() == 3 && version.contains(":w6-"),
        "{version}"
    );
    let dry = invoke(&["delete-records", &session, "--seq", "1", "--dry-run"], 0);
    assert!(dry.contains("\"sequences\":[1,2]"), "{dry}");
    assert_eq!(
        snapshot_tree(&history_root),
        before,
        "dry-run mutated history"
    );
    let refused = install
        .command()
        .args(["sessions", "delete-records", &session, "--seq", "3"])
        .arg("--project")
        .arg(&project)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert!(refused.stdout.is_empty());
    let refused_stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        refused_stderr.contains("\"sequences\":[3,4]"),
        "{refused_stderr}"
    );
    assert!(
        refused_stderr.contains("\"temporary_bytes\""),
        "{refused_stderr}"
    );
    assert_eq!(
        snapshot_tree(&history_root),
        before,
        "non-interactive refusal mutated history"
    );
    let preview_version = field(&dry, "\"version\":\"").expect("preview version");
    assert_eq!(preview_version, version);
    let applied = invoke(
        &[
            "delete-records",
            &session,
            "--seq",
            "1",
            "--yes",
            "--if-version",
            &preview_version,
        ],
        0,
    );
    assert!(applied.contains("\"applied\":true"), "{applied}");
    let stale = install
        .command()
        .args([
            "sessions",
            "delete-records",
            &session,
            "--seq",
            "3",
            "--yes",
            "--if-version",
        ])
        .arg(preview_version)
        .arg("--project")
        .arg(&project)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(stale.status.code(), Some(1), "{stale:?}");
    assert!(String::from_utf8_lossy(&stale.stderr).contains("stale version"));
    let records = invoke(&["records", &session, "--json", "--limit", "10"], 0);
    assert!(!records.contains("first record"), "{records}");
    assert!(records.contains("second record"), "{records}");
    assert_ne!(
        field(&records, "\"version\":\"").expect("rewritten version"),
        version
    );
    for args in [
        vec!["sessions", "list"],
        vec!["sessions", "list", "--store", "x"],
        vec!["sessions", "list", "--project"],
    ] {
        let output = install
            .command()
            .args(&args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
    }
    let missing = install
        .command()
        .args(["sessions", "list", "--project"])
        .arg(install.root.join("absent"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1), "{missing:?}");
    assert!(String::from_utf8_lossy(&missing.stderr).contains("nxa sessions:"));
}

#[test]
#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn windows_server_and_headless_continue_the_same_checkout_history() {
    let install = Installation::new();
    let project = install.root.join("checkout 双客户端");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("note.txt"), b"synthetic project input").unwrap();
    let provider = MockProvider::start();
    let config = install.root.join("config.json");
    fs::write(&config, provider.config("NXA_CLI_KEY")).unwrap();
    let field = |line: &str, prefix: &str| -> Option<String> {
        let start = line.find(prefix)? + prefix.len();
        let rest = &line[start..];
        let end = rest.find('"')?;
        Some(rest[..end].to_owned())
    };

    let (mut server, port) = spawn_cli_server(&install, &config, &project);
    let (status, body) = http_request(
        port,
        "POST",
        "/sessions",
        Some(CLI_HTTP_TOKEN),
        r#"{"project":"default","provider":"mock"}"#,
    )
    .unwrap();
    assert_eq!(status, 201, "{body}");
    let session = field(&body, "\"session\":\"").expect("session id");
    let (status, body) = http_request(
        port,
        "POST",
        &format!("/sessions/{session}/runs"),
        Some(CLI_HTTP_TOKEN),
        r#"{"input":"desktop prompt"}"#,
    )
    .unwrap();
    assert_eq!(status, 201, "{body}");
    let run = field(&body, "\"run\":\"").expect("run id");
    let (status, body) = http_request(
        port,
        "GET",
        &format!("/sessions/{session}/runs/{run}/events"),
        Some(CLI_HTTP_TOKEN),
        "",
    )
    .unwrap();
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("run-finished"), "{body}");
    server.kill().unwrap();
    assert!(server.wait().unwrap().code().is_some());

    let mut headless = install
        .command()
        .args(["headless", "--stdio", "--config"])
        .arg(&config)
        .args(["--history-default", "--strict-tools", "--tools-root"])
        .arg(&project)
        .env("NXA_CLI_KEY", "synthetic")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = headless.stdin.take().unwrap();
    let stdout = headless.stdout.take().unwrap();
    let (lines_tx, lines_rx) = std::sync::mpsc::channel::<String>();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if lines_tx.send(line).is_err() {
                break;
            }
        }
    });
    let send = |stdin: &mut std::process::ChildStdin, line: &str| {
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    };
    let wait = |predicate: &dyn Fn(&str) -> bool| -> String {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let line = lines_rx
                .recv_timeout(remaining)
                .unwrap_or_else(|_| panic!("timed out waiting for headless frame"));
            if predicate(&line) {
                return line;
            }
        }
    };
    send(
        &mut stdin,
        r#"{"v":1,"kind":"hello","protocol":{"min":1,"max":1},"client":"cli-continuity"}"#,
    );
    let ready = wait(&|line| line.contains("\"kind\":\"ready\""));
    assert!(ready.contains("\"history\""), "{ready}");
    send(
        &mut stdin,
        r#"{"v":1,"kind":"request","id":"list","op":"history.list","request":"req-list","limit":10}"#,
    );
    let listed = wait(&|line| line.contains("\"id\":\"list\""));
    assert!(listed.contains("\"reply\":\"accepted\""), "{listed}");
    assert!(listed.contains(&session), "{listed}");
    send(
        &mut stdin,
        &format!(
            r#"{{"v":1,"kind":"request","id":"restore","op":"history.restore","target":"{session}"}}"#
        ),
    );
    let restored = wait(&|line| line.contains("\"id\":\"restore\""));
    assert!(restored.contains("\"reply\":\"accepted\""), "{restored}");
    assert!(restored.contains("desktop prompt"), "{restored}");
    send(
        &mut stdin,
        &format!(
            r#"{{"v":1,"kind":"request","id":"submit","op":"submit","session":"{session}","request":"req-follow","input":"tui prompt","profile":"stdio-test","model":"m"}}"#
        ),
    );
    let submitted = wait(&|line| line.contains("\"id\":\"submit\""));
    assert!(submitted.contains("\"reply\":\"accepted\""), "{submitted}");
    let run = field(&submitted, "\"run\":\"").expect("headless run id");
    wait(&|line| line.contains("\"type\":\"run-finished\"") && line.contains(&run));
    drop(stdin);
    assert!(headless.wait().unwrap().success());
    reader.join().unwrap();

    let (mut server, port) = spawn_cli_server(&install, &config, &project);
    let (status, listed) =
        http_request(port, "GET", "/sessions", Some(CLI_HTTP_TOKEN), "").unwrap();
    assert_eq!(status, 200, "{listed}");
    assert!(
        listed.contains(&format!("\"session\":\"{session}\"")),
        "{listed}"
    );
    assert!(!listed.contains("\"last_session\""), "{listed}");
    let (status, history) = http_request(
        port,
        "GET",
        &format!("/sessions/{session}/history"),
        Some(CLI_HTTP_TOKEN),
        "",
    )
    .unwrap();
    assert_eq!(status, 200, "{history}");
    assert!(history.contains("tui prompt"), "{history}");
    server.kill().unwrap();
    assert!(server.wait().unwrap().code().is_some());
    assert_eq!(provider.finish(), 2);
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
