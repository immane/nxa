#![forbid(unsafe_code)]

//! Project catalog over the real loopback transport: canonical path
//! admission, persistence, per-session binding, and disabled-mode refusal.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nxa_server::Server;
use nxa_server::projects::ProjectCatalog;
use serde_json::Value;

const TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn address(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

fn round_trip(port: u16, raw: &str) -> (u16, Value) {
    let (status, _, payload) = round_trip_bytes(port, raw);
    (
        status,
        serde_json::from_slice(&payload).expect("JSON response body"),
    )
}

fn round_trip_bytes(port: u16, raw: &str) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(address(port)).expect("loopback connects");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout sets");
    stream.write_all(raw.as_bytes()).expect("request writes");
    let mut body = Vec::new();
    stream.read_to_end(&mut body).expect("response reads");
    let separator = body
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("framed response");
    let head = String::from_utf8(body[..separator].to_vec()).expect("response headers are text");
    let status = head
        .split_whitespace()
        .nth(1)
        .expect("status line")
        .parse()
        .expect("numeric status");
    (status, head, body.split_off(separator + 4))
}

fn get(port: u16, path: &str, authenticated: bool) -> (u16, Value) {
    let auth = if authenticated {
        format!("authorization: Bearer {TOKEN}\r\n")
    } else {
        String::new()
    };
    round_trip(
        port,
        &format!("GET {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n{auth}\r\n"),
    )
}

fn post(port: u16, path: &str, body: &str) -> (u16, Value) {
    round_trip(
        port,
        &format!(
            "POST {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nauthorization: Bearer {TOKEN}\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
}

fn delete(port: u16, path: &str) -> (u16, Value) {
    round_trip(
        port,
        &format!(
            "DELETE {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nauthorization: Bearer {TOKEN}\r\n\r\n"
        ),
    )
}

fn temp_root(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("nxa-project-flow-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("temp root exists");
    path
}

fn spawn(server: Server) -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("ephemeral port binds");
    let port = listener.local_addr().expect("port known").port();
    let server = Arc::new(server);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let server = Arc::clone(&server);
            std::thread::spawn(move || server.handle_connection(stream));
        }
    });
    port
}

fn development_server(root: &Path, catalog_path: Option<PathBuf>) -> Server {
    development_server_with_projects(root, ProjectCatalog::default(), catalog_path)
}

fn development_server_with_projects(
    root: &Path,
    catalog: ProjectCatalog,
    catalog_path: Option<PathBuf>,
) -> Server {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .expect("test executor builds");
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    std::mem::forget(runtime);
    server
        .set_tools_mode(nxa_server::ToolsMode::Development {
            root: root.to_path_buf(),
        })
        .expect("development root is valid");
    server.set_auth_token(TOKEN).expect("token validates");
    server.set_projects(catalog, catalog_path);
    server
}

fn disabled_server() -> Server {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .expect("test executor builds");
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    std::mem::forget(runtime);
    server.set_auth_token(TOKEN).expect("token validates");
    server
}

#[test]
fn project_browse_lists_only_visible_relative_names() {
    let root = temp_root("file-browse");
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.rs"), b"private content").unwrap();
    std::fs::create_dir_all(root.join("src/nested/deeper")).unwrap();
    std::fs::write(root.join("src/nested/deeper/find_me.txt"), b"nested").unwrap();
    std::fs::create_dir(root.join("src/.hidden")).unwrap();
    std::fs::write(root.join("src/.hidden/find_me.txt"), b"hidden").unwrap();
    std::fs::write(root.join(".env"), b"secret").unwrap();
    std::os::unix::fs::symlink(&root, root.join("linked")).unwrap();
    let port = spawn(development_server(&root, None));

    let (status, body) = post(port, "/projects/default/files", "{}");
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["items"],
        serde_json::json!([{"name":"src","directory":true}])
    );
    assert_eq!(body["truncated"], false);
    let (status, body) = post(
        port,
        "/projects/default/files",
        r#"{"directory":"src","query":"MAIN"}"#,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["items"],
        serde_json::json!([{"name":"main.rs","directory":false}])
    );
    assert_eq!(body["truncated"], false);
    let (status, body) = post(port, "/projects/default/files", r#"{"query":"FIND_ME"}"#);
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["items"],
        serde_json::json!([{"name":"src/nested/deeper/find_me.txt","directory":false}])
    );
    assert_eq!(body["truncated"], false);
    let (status, body) = post(
        port,
        "/projects/default/files",
        r#"{"directory":"src","query":"FIND_ME"}"#,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["items"],
        serde_json::json!([{"name":"nested/deeper/find_me.txt","directory":false}])
    );
    assert_eq!(body["truncated"], false);
    let (status, body) = post(port, "/projects/default/files", r#"{"query":"DEEPER"}"#);
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["items"],
        serde_json::json!([{"name":"src/nested/deeper","directory":true}])
    );
    assert_eq!(body["truncated"], false);
    let overflow = root.join("overflow");
    std::fs::create_dir(&overflow).unwrap();
    for index in 0..85 {
        std::fs::write(overflow.join(format!("item-{index:02}.txt")), b"x").unwrap();
    }
    let (status, body) = post(
        port,
        "/projects/default/files",
        r#"{"directory":"overflow","query":"item-"}"#,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 80);
    assert_eq!(body["truncated"], true);
    for directory in ["..", "/", "linked", ".git", "src/../src"] {
        let body = serde_json::json!({"directory": directory}).to_string();
        assert_eq!(post(port, "/projects/default/files", &body).0, 404);
    }
    let request = format!(
        "POST /projects/default/files HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\ncontent-length: 2\r\n\r\n{{}}"
    );
    assert_eq!(round_trip(port, &request).0, 401);
}

#[test]
fn project_image_previews_require_authentication_and_stay_inside_the_session_project() {
    let root = temp_root("image-preview");
    let project = root.join("project");
    std::fs::create_dir(&project).unwrap();
    let png = include_bytes!("../web/icon-192.png");
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
    std::fs::write(project.join("plot 1.png"), png).unwrap();
    std::fs::write(project.join("plot.svg"), svg).unwrap();
    std::fs::write(project.join("fake.png"), b"not an image").unwrap();
    std::fs::write(root.join("outside.png"), png).unwrap();
    std::fs::write(root.join("default.png"), png).unwrap();
    let large = std::fs::File::create(project.join("big.png")).unwrap();
    large.set_len(nxa_core::IMAGE_MAX_BYTES + 1).unwrap();
    std::os::unix::fs::symlink(root.join("outside.png"), project.join("link.png")).unwrap();
    std::fs::hard_link(root.join("outside.png"), project.join("hard.png")).unwrap();
    let port = spawn(development_server(&root, None));
    let (status, body) = post(
        port,
        "/projects",
        &serde_json::json!({ "path": project }).to_string(),
    );
    assert_eq!(status, 201, "{body}");
    let (status, body) = post(
        port,
        "/sessions",
        &serde_json::json!({ "project": body["project"]["id"] }).to_string(),
    );
    assert_eq!(status, 201, "{body}");
    let session = body["session"].as_str().unwrap();
    let endpoint = format!("/sessions/{session}/project-image");
    let preview = |path: &str, authorization: &str, origin: &str| {
        let body = serde_json::json!({ "path": path }).to_string();
        round_trip_bytes(
            port,
            &format!(
                "POST {endpoint} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n{authorization}{origin}content-length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
    };
    let auth = format!("authorization: Bearer {TOKEN}\r\n");
    assert_eq!(preview("plot 1.png", "", "").0, 401);
    assert_eq!(
        preview("plot 1.png", &auth, "origin: http://example.invalid\r\n").0,
        403
    );
    let (status, head, body) = preview("plot 1.png", &auth, "");
    assert_eq!(status, 200);
    assert!(head.contains("content-type: application/octet-stream"));
    assert!(head.contains("content-disposition: attachment"));
    assert!(head.contains("cache-control: no-store"));
    assert!(head.contains("x-content-type-options: nosniff"));
    assert_eq!(body, png);
    let absolute = project.canonicalize().unwrap().join("plot.svg");
    let (status, _, body) = preview(absolute.to_str().unwrap(), &auth, "");
    assert_eq!(status, 200);
    assert_eq!(body, svg);
    let (status, _, body) = preview("fake.png", &auth, "");
    assert_eq!(status, 404);
    assert!(
        String::from_utf8_lossy(&body).contains("does not match its file extension"),
        "{}",
        String::from_utf8_lossy(&body)
    );
    let (status, _, body) = preview("big.png", &auth, "");
    assert_eq!(status, 404);
    assert!(
        String::from_utf8_lossy(&body).contains("4 MiB preview limit"),
        "{}",
        String::from_utf8_lossy(&body)
    );
    for path in [
        "../outside.png",
        "link.png",
        "hard.png",
        "fake.png",
        "big.png",
    ] {
        assert_eq!(preview(path, &auth, "").0, 404, "{path}");
    }
    let absolute = root.canonicalize().unwrap().join("outside.png");
    assert_eq!(preview(absolute.to_str().unwrap(), &auth, "").0, 404);

    let (status, body) = post(port, "/sessions", "{}");
    assert_eq!(status, 201, "{body}");
    let session = body["session"].as_str().unwrap();
    let payload = r#"{"path":"default.png"}"#;
    let (status, _, body) = round_trip_bytes(
        port,
        &format!(
            "POST /sessions/{session}/project-image HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n{auth}content-length: {}\r\n\r\n{payload}",
            payload.len()
        ),
    );
    assert_eq!(status, 200);
    assert_eq!(body, png);

    let disabled = spawn(disabled_server());
    let (_, body) = post(disabled, "/sessions", "{}");
    let session = body["session"].as_str().unwrap();
    assert_eq!(
        post(
            disabled,
            &format!("/sessions/{session}/project-image"),
            r#"{"path":"plot.svg"}"#
        )
        .0,
        404
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_names_default_to_folder_names_and_picker_requires_auth_and_local_tools() {
    let root = temp_root("default-name");
    let extra = root.join("Folder with spaces");
    let second = root.join("second");
    std::fs::create_dir(&extra).unwrap();
    std::fs::create_dir(&second).unwrap();
    let port = spawn(development_server(&root, None));
    let (status, body) = post(
        port,
        "/projects",
        &serde_json::json!({ "path": extra }).to_string(),
    );
    assert_eq!(status, 201, "omitted name uses the folder: {body}");
    assert_eq!(body["project"]["name"], "Folder with spaces");
    let (status, body) = post(
        port,
        "/projects",
        &serde_json::json!({ "path": second, "name": "  " }).to_string(),
    );
    assert_eq!(status, 201);
    assert_eq!(body["project"]["name"], "second");
    let (status, _) = post(
        port,
        "/projects",
        &serde_json::json!({ "path": second, "name": 42 }).to_string(),
    );
    assert_eq!(status, 400, "non-string names are still invalid");
    let (status, _) = round_trip(
        port,
        &format!(
            "POST /projects/pick-folder HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\ncontent-length: 2\r\n\r\n{{}}"
        ),
    );
    assert_eq!(status, 401, "unauthenticated callers cannot open a dialog");
    let (status, _) = post(spawn(disabled_server()), "/projects/pick-folder", "{}");
    assert_eq!(status, 409, "disabled tools cannot open a native dialog");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_metadata_reports_offline_tools_without_changing_project_availability() {
    let root = temp_root("offline");
    let mut server = development_server(&root, None);
    server
        .set_tools_settings(&nxa_config::ToolsSettings {
            network_access: false,
            ..Default::default()
        })
        .unwrap();
    let port = spawn(server);
    let (status, body) = get(port, "/projects", true);
    assert_eq!(status, 200);
    assert_eq!(body["enabled"], true);
    assert_eq!(body["network_access"], false);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn projects_are_validated_persisted_and_bound_to_sessions() {
    let root = temp_root("catalog");
    let extra = root.join("extra");
    let second = root.join("second");
    std::fs::create_dir_all(&extra).expect("extra root exists");
    std::fs::create_dir_all(&second).expect("second root exists");
    let catalog_path = root.join("projects.json");
    let port = spawn(development_server(&root, Some(catalog_path.clone())));

    let (status, body) = get(port, "/projects", false);
    assert_eq!(status, 401, "projects require authentication: {body}");

    let (status, body) = get(port, "/projects", true);
    assert_eq!(status, 200, "projects are reported: {body}");
    assert_eq!(body["enabled"], true);
    assert_eq!(body["mode"], "development");
    assert_eq!(body["network_access"], true);
    assert_eq!(body["default"]["id"], "default");
    assert_eq!(
        body["default"]["path"].as_str().expect("default path"),
        std::fs::canonicalize(&root).unwrap().to_str().unwrap()
    );
    assert_eq!(body["projects"].as_array().unwrap().len(), 0);
    assert_eq!(body["projects"].as_array().unwrap().len(), 0);

    let add = format!(
        r#"{{"name":"Extra workspace","path":{:?}}}"#,
        std::fs::canonicalize(&extra).unwrap().to_str().unwrap()
    );
    let (status, body) = post(port, "/projects", &add);
    assert_eq!(status, 201, "project admits: {body}");
    let project = body["project"]["id"]
        .as_str()
        .expect("project id")
        .to_owned();
    assert_eq!(project, "project-1");
    assert_eq!(body["projects"].as_array().unwrap().len(), 1);
    assert_eq!(body["projects"][0]["name"], "Extra workspace");

    let (status, body) = post(port, "/projects", &add);
    assert_eq!(status, 409, "duplicate canonical path is refused: {body}");
    let default_duplicate = format!(
        r#"{{"name":"Startup again","path":{:?}}}"#,
        std::fs::canonicalize(&root).unwrap().to_str().unwrap()
    );
    let (status, body) = post(port, "/projects", &default_duplicate);
    assert_eq!(
        status, 409,
        "the startup workspace cannot be registered twice: {body}"
    );
    let (status, body) = post(port, "/projects", r#"{"name":"Root","path":"/"}"#);
    assert_eq!(status, 400, "the filesystem root is refused: {body}");
    let (status, body) = post(
        port,
        "/projects",
        r#"{"name":"Relative","path":"relative/path"}"#,
    );
    assert_eq!(status, 400, "relative paths are refused: {body}");

    let persisted = ProjectCatalog::load(&catalog_path)
        .expect("catalog loads")
        .expect("catalog exists");
    assert_eq!(persisted.projects().len(), 1);
    assert_eq!(persisted.projects()[0].id, project);

    let (status, body) = post(port, "/sessions", &format!(r#"{{"project":{project:?}}}"#));
    assert_eq!(status, 201, "a session binds the project: {body}");
    assert_eq!(body["project"], project);
    assert!(body["session"].is_string());

    let (status, body) = delete(port, &format!("/projects/{project}"));
    assert_eq!(status, 409, "an in-use project cannot be removed: {body}");
    let (status, body) = delete(port, "/projects/default");
    assert_eq!(status, 400, "the startup project is reserved: {body}");

    let second_add = format!(
        r#"{{"name":"Second","path":{:?}}}"#,
        std::fs::canonicalize(&second).unwrap().to_str().unwrap()
    );
    let (status, body) = post(port, "/projects", &second_add);
    assert_eq!(status, 201, "second project admits: {body}");
    let second_id = body["project"]["id"]
        .as_str()
        .expect("project id")
        .to_owned();
    let (status, body) = delete(port, &format!("/projects/{second_id}"));
    assert_eq!(status, 200, "an unused project is removed: {body}");
    assert_eq!(body["projects"].as_array().unwrap().len(), 1);

    let (_, session) = post(port, "/sessions", &format!(r#"{{"project":{project:?}}}"#));
    let keep = extra.join("keep.txt");
    std::fs::write(&keep, "keep").unwrap();
    assert_eq!(post(port, "/projects/default/remove", "{}").0, 400);
    let (status, body) = post(port, &format!("/projects/{project}/remove"), "{}");
    assert_eq!(
        status, 200,
        "the project and its sessions are removed: {body}"
    );
    assert_eq!(body["deleted_sessions"].as_array().unwrap().len(), 2);
    assert!(
        body["deleted_sessions"]
            .as_array()
            .unwrap()
            .contains(&session["session"])
    );
    assert_eq!(body["projects"], serde_json::json!([]));
    assert_eq!(std::fs::read_to_string(keep).unwrap(), "keep");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn stale_server_catalog_edits_preserve_external_additions() {
    let root = temp_root("stale-catalog");
    let a = root.join("a");
    let b = root.join("b");
    let c = root.join("c");
    let d = root.join("d");
    let e = root.join("e");
    for directory in [&a, &b, &c, &d, &e] {
        std::fs::create_dir(directory).expect("project directory exists");
    }
    let catalog_path = root.join("projects.json");
    let port = spawn(development_server(&root, Some(catalog_path.clone())));
    let entries = |body: &Value| {
        body["projects"]
            .as_array()
            .expect("projects array")
            .iter()
            .map(|project| {
                (
                    project["id"].as_str().expect("project id").to_owned(),
                    project["name"].as_str().expect("project name").to_owned(),
                )
            })
            .collect::<Vec<_>>()
    };

    let add_a = serde_json::json!({"name": "A", "path": a}).to_string();
    let (status, added) = post(port, "/projects", &add_a);
    assert_eq!(status, 201, "{added}");
    assert_eq!(added["project"]["id"], "project-1");

    // An external TUI/App process adds project-2 without notifying the server.
    let mut external = ProjectCatalog::load(&catalog_path)
        .expect("catalog loads")
        .unwrap_or_default();
    let external_b = external.add("B", &b).expect("external add succeeds");
    external
        .save(&catalog_path)
        .expect("external catalog saves");
    assert_eq!(external_b.id, "project-2");

    // The server snapshot still only contains project-1. Renaming project-1
    // must merge with the on-disk catalog rather than overwrite project-2.
    let (status, renamed) = post(
        port,
        "/projects/project-1/rename",
        r#"{"name":"A renamed"}"#,
    );
    assert_eq!(status, 200, "{renamed}");
    assert_eq!(
        entries(&renamed),
        vec![
            ("project-1".to_owned(), "A renamed".to_owned()),
            ("project-2".to_owned(), "B".to_owned()),
        ]
    );
    let saved = ProjectCatalog::load(&catalog_path)
        .expect("catalog loads")
        .expect("catalog exists");
    assert_eq!(saved.find("project-1").unwrap().name, "A renamed");
    assert_eq!(saved.find("project-2").unwrap().name, "B");

    // Add project-3 outside the server, then delete project-2 from the stale
    // server snapshot. The external addition must survive removal.
    let mut external = ProjectCatalog::load(&catalog_path)
        .expect("catalog loads")
        .expect("catalog exists");
    let external_c = external.add("C", &c).expect("external add succeeds");
    external
        .save(&catalog_path)
        .expect("external catalog saves");
    assert_eq!(external_c.id, "project-3");

    let (status, removed) = delete(port, "/projects/project-2");
    assert_eq!(status, 200, "{removed}");
    assert_eq!(
        entries(&removed),
        vec![
            ("project-1".to_owned(), "A renamed".to_owned()),
            ("project-3".to_owned(), "C".to_owned()),
        ]
    );
    let saved = ProjectCatalog::load(&catalog_path)
        .expect("catalog loads")
        .expect("catalog exists");
    assert!(saved.find("project-2").is_none());
    assert!(saved.find("project-3").is_some());

    // Add project-4 externally, then add project-5 through the server. The
    // server must allocate the next ID after the external entry and keep it.
    let mut external = ProjectCatalog::load(&catalog_path)
        .expect("catalog loads")
        .expect("catalog exists");
    let external_d = external.add("D", &d).expect("external add succeeds");
    external
        .save(&catalog_path)
        .expect("external catalog saves");
    assert_eq!(external_d.id, "project-4");

    let add_e = serde_json::json!({"name": "E", "path": e}).to_string();
    let (status, added) = post(port, "/projects", &add_e);
    assert_eq!(status, 201, "{added}");
    assert_eq!(added["project"]["id"], "project-5");
    assert_eq!(
        entries(&added),
        vec![
            ("project-1".to_owned(), "A renamed".to_owned()),
            ("project-3".to_owned(), "C".to_owned()),
            ("project-4".to_owned(), "D".to_owned()),
            ("project-5".to_owned(), "E".to_owned()),
        ]
    );
    let saved = ProjectCatalog::load(&catalog_path)
        .expect("catalog loads")
        .expect("catalog exists");
    assert_eq!(saved.projects().len(), 4);
    assert!(saved.find("project-3").is_some());
    assert!(saved.find("project-4").is_some());
    assert!(saved.find("project-5").is_some());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn live_server_reloads_external_catalog_additions_for_listing_and_sessions() {
    let root = temp_root("live-external");
    let external_root = root.join("external");
    std::fs::create_dir(&external_root).expect("external project exists");
    let catalog_path = root.join("projects.json");
    let port = spawn(development_server(&root, Some(catalog_path.clone())));

    let external = {
        let mut catalog = ProjectCatalog::default();
        let project = catalog
            .add("External", &external_root)
            .expect("external add succeeds");
        catalog.save(&catalog_path).expect("external catalog saves");
        project
    };
    assert_eq!(external.id, "project-1");

    let (status, listing) = get(port, "/projects", true);
    assert_eq!(status, 200, "{listing}");
    assert_eq!(listing["projects"][0]["id"], "project-1");
    assert_eq!(listing["projects"][0]["name"], "External");
    assert_eq!(listing["projects"][0]["available"], true);

    let (status, created) = post(port, "/sessions", r#"{"project":"project-1"}"#);
    assert_eq!(status, 201, "external addition binds a session: {created}");
    assert_eq!(created["project"], "project-1");

    {
        let mut catalog = ProjectCatalog::load(&catalog_path)
            .expect("catalog loads")
            .expect("catalog exists");
        catalog
            .rename("project-1", "Renamed", None)
            .expect("external rename succeeds");
        catalog.save(&catalog_path).expect("external catalog saves");
    }
    let (status, listing) = get(port, "/projects", true);
    assert_eq!(status, 200, "{listing}");
    assert_eq!(listing["projects"][0]["name"], "Renamed");

    {
        let mut catalog = ProjectCatalog::load(&catalog_path)
            .expect("catalog loads")
            .expect("catalog exists");
        catalog
            .remove("project-1")
            .expect("external remove succeeds");
        catalog.save(&catalog_path).expect("external catalog saves");
    }
    let (status, refused) = post(port, "/sessions", r#"{"project":"project-1"}"#);
    assert_eq!(
        status, 400,
        "externally removed project is unknown: {refused}"
    );
    let runs = format!("/sessions/{}/runs", created["session"].as_str().unwrap());
    let submit = || post(port, &runs, r#"{"input":"check binding"}"#);
    assert_eq!(submit().0, 409);
    let mut replacement = ProjectCatalog::default();
    let other = root.join("other");
    std::fs::create_dir(&other).unwrap();
    assert_eq!(replacement.add("Other", &other).unwrap().id, external.id);
    replacement.save(&catalog_path).unwrap();
    assert_eq!(submit().0, 409, "a reused ID must not retarget live tools");
    let mut restored = ProjectCatalog::default();
    restored.add("Renamed", &external_root).unwrap();
    restored.save(&catalog_path).unwrap();
    assert_eq!(submit().0, 201, "the original root remains authorized");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn unavailable_project_roots_are_preserved_but_not_usable() {
    let root = temp_root("unavailable");
    let first = root.join("first");
    let second = root.join("second");
    let third = root.join("third");
    std::fs::create_dir(&first).expect("first project exists");
    std::fs::create_dir(&second).expect("second project exists");
    let catalog_path = root.join("projects.json");
    let mut catalog = ProjectCatalog::default();
    let first_entry = catalog.add("First", &first).expect("first admits");
    let second_entry = catalog.add("Second", &second).expect("second admits");
    catalog.save(&catalog_path).expect("catalog saves");
    std::fs::remove_dir_all(&first).expect("first directory is removed");

    let loaded = ProjectCatalog::load(&catalog_path)
        .expect("unavailable roots do not invalidate the catalog")
        .expect("catalog exists");
    assert_eq!(loaded.projects().len(), 2);
    assert!(!loaded.find(&first_entry.id).unwrap().available());
    assert!(loaded.find(&second_entry.id).unwrap().available());
    let port = spawn(development_server_with_projects(
        &root,
        loaded,
        Some(catalog_path.clone()),
    ));

    let (status, listing) = get(port, "/projects", true);
    assert_eq!(status, 200, "{listing}");
    let items = listing["projects"].as_array().expect("projects array");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], first_entry.id);
    assert_eq!(items[0]["name"], "First");
    assert_eq!(items[0]["available"], false);
    assert!(items[0].get("path").is_some());
    assert_eq!(items[1]["id"], second_entry.id);
    assert_eq!(items[1]["available"], true);

    let (status, refused) = post(
        port,
        "/sessions",
        &serde_json::json!({"project": &first_entry.id}).to_string(),
    );
    assert_eq!(
        status, 400,
        "unavailable root cannot bind a session: {refused}"
    );
    assert_eq!(refused["error"], "project path is unavailable");
    let (status, created) = post(
        port,
        "/sessions",
        &serde_json::json!({"project": &second_entry.id}).to_string(),
    );
    assert_eq!(status, 201, "{created}");
    assert_eq!(created["project"], second_entry.id);

    let (status, _) = post(port, &format!("/projects/{}/files", first_entry.id), "{}");
    assert_eq!(status, 404, "unavailable root cannot browse files");
    let (status, _) = post(port, &format!("/projects/{}/files", second_entry.id), "{}");
    assert_eq!(status, 200);

    let (status, renamed) = post(
        port,
        &format!("/projects/{}/rename", first_entry.id),
        r#"{"name":"Missing"}"#,
    );
    assert_eq!(
        status, 200,
        "unavailable entries keep their stable ID: {renamed}"
    );
    assert_eq!(renamed["projects"][0]["id"], first_entry.id);
    assert_eq!(renamed["projects"][0]["name"], "Missing");
    assert_eq!(renamed["projects"][0]["available"], false);

    std::fs::create_dir(&third).expect("third project exists");
    let add_third = serde_json::json!({"name": "Third", "path": third}).to_string();
    let (status, added) = post(port, "/projects", &add_third);
    assert_eq!(status, 201, "{added}");
    assert_eq!(
        added["project"]["id"], "project-3",
        "the unavailable entry still owns project-1"
    );
    let saved = ProjectCatalog::load(&catalog_path)
        .expect("catalog loads")
        .expect("catalog exists");
    assert_eq!(saved.find(&first_entry.id).unwrap().name, "Missing");
    assert!(saved.find(&second_entry.id).is_some());
    assert!(saved.find("project-3").is_some());

    std::fs::create_dir(&first).expect("first directory is restored");
    let (status, recreated) = post(
        port,
        "/sessions",
        &serde_json::json!({"project": &first_entry.id}).to_string(),
    );
    assert_eq!(
        status, 201,
        "validated root becomes usable again: {recreated}"
    );
    assert_eq!(recreated["project"], first_entry.id);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn disabled_or_container_modes_refuse_projects_without_exposing_paths() {
    let port = spawn(disabled_server());
    let (status, body) = get(port, "/projects", true);
    assert_eq!(status, 200, "disabled mode reports availability: {body}");
    assert_eq!(body["enabled"], false);
    assert_eq!(body["mode"], "none");
    assert!(body["network_access"].is_null());
    assert!(body.get("default").is_none());
    assert_eq!(body["projects"].as_array().unwrap().len(), 0);

    let (status, body) = post(port, "/projects", r#"{"name":"Nope","path":"/tmp"}"#);
    assert_eq!(status, 409, "disabled mode refuses additions: {body}");
    let (status, body) = post(port, "/sessions", r#"{"project":"default"}"#);
    assert_eq!(status, 400, "disabled mode refuses session binding: {body}");
    assert!(body["error"].is_string());

    let mut desktop = disabled_server();
    desktop.set_desktop_launcher();
    let desktop = spawn(desktop);
    let (status, body) = get(desktop, "/projects", true);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["mode"], "none");
    assert_eq!(body["enabled"], false);
    assert_eq!(body["desktop_project_picker"], true);
    assert!(body["network_access"].is_null());
    assert!(body.get("default").is_none());
}

#[cfg(feature = "container")]
#[test]
fn container_mode_reports_allocation_without_host_paths() {
    let root = temp_root("container-report");
    std::fs::create_dir_all(&root).unwrap();
    let server = |allocation: Option<nxa_server::ContainerAllocation>| {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .expect("test executor builds");
        let mut server = Server::scripted_for_tests(runtime.handle().clone());
        std::mem::forget(runtime);
        server.set_auth_token(TOKEN).expect("token validates");
        server
            .set_tools_mode(nxa_server::ToolsMode::Container {
                root: root.clone(),
                gateway_image: "nxa-gateway:test".into(),
                workload_image: "nxa-workload:test".into(),
            })
            .expect("container root binds");
        if let Some(allocation) = allocation {
            server.set_container_allocation(allocation);
        }
        spawn(server)
    };

    let (status, body) = get(server(None), "/projects", true);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["mode"], "container");
    assert_eq!(body["enabled"], false);
    assert!(
        body["allocation"].is_null(),
        "disposable sessions are unmanaged"
    );
    assert_eq!(body["mounts"], serde_json::json!([]));
    assert_eq!(body["images"]["gateway"], "nxa-gateway:test");
    assert_eq!(body["images"]["workload"], "nxa-workload:test");

    let (_, body) = get(
        server(Some(nxa_server::ContainerAllocation::Shared)),
        "/projects",
        true,
    );
    assert_eq!(body["allocation"], "shared");
    let port = server(Some(nxa_server::ContainerAllocation::Dedicated));
    let (_, body) = get(port, "/projects", true);
    assert_eq!(body["allocation"], "dedicated");
    assert_eq!(body["enabled"], true);
    assert_eq!(body["default"]["id"], "default");
    let other = temp_root("container-other");
    let payload = serde_json::json!({"name":"Other","path":other});
    let (status, added) = post(port, "/projects", &payload.to_string());
    assert_eq!(status, 201, "{added}");
    assert!(!added.to_string().contains(other.to_str().unwrap()));
    let id = added["project"]["id"].as_str().unwrap();
    let (status, _) = post(port, &format!("/projects/{id}/files"), "{}");
    assert_eq!(status, 200);
    std::fs::remove_dir_all(other).unwrap();
    let text = String::from_utf8(body.to_string().into_bytes()).unwrap();
    assert!(
        !text.contains(root.to_str().unwrap()),
        "no host paths are reported"
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn configuration_and_project_writes_require_configured_authentication() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .expect("test executor builds");
    let server = Server::scripted_for_tests(runtime.handle().clone());
    std::mem::forget(runtime);
    let port = spawn(server);

    let (status, body) = post(port, "/projects", r#"{"name":"Nope","path":"/tmp"}"#);
    assert_eq!(
        status, 503,
        "project writes require configured auth: {body}"
    );
    let (status, body) = post(
        port,
        "/config/providers",
        r#"{"id":"p","display_name":"P","adapter":"direct","protocol":"chat_completions","endpoint":null,"credential":{"env":"KEY"},"default_model":"m"}"#,
    );
    assert_eq!(
        status, 503,
        "provider writes require configured auth: {body}"
    );
    let (status, body) = post(
        port,
        "/config/models",
        r#"{"id":"m","provider":"p","name":"m"}"#,
    );
    assert_eq!(status, 503, "model writes require configured auth: {body}");
    let (status, body) = get(port, "/projects", false);
    assert_eq!(
        status, 200,
        "the read-only project summary remains public: {body}"
    );
    assert_eq!(body["enabled"], false);
}
