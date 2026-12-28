use nxa_sdk::{Error, Launch, Outcome, Session};
use serde_json::json;
use std::{env, fs, path::PathBuf, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const DEADLINE: Duration = Duration::from_secs(20);

#[tokio::test]
#[ignore = "requires NXA_TEST_BINARY and a synthetic NXA_SDK_FIXTURE_KEY"]
async fn private_session_with_loopback_provider() {
    let binary = PathBuf::from(env::var_os("NXA_TEST_BINARY").unwrap());
    assert!(env::var("NXA_SDK_FIXTURE_KEY").is_ok_and(|v| v == "fixture"));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace with spaces");
    fs::create_dir(&root).unwrap();
    let config = temp.path().join("config.json");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let document = json!({
        "revision":2, "providers":[{"id":"mock","display_name":"Mock","adapter":"direct",
            "protocol":"chat_completions","endpoint":endpoint,
            "credential":{"env":"NXA_SDK_FIXTURE_KEY"},"default_model":"test-model"}],
        "models":[{"id":"local","provider":"mock","name":"test-model"}],
        "favourites":[],"recent":[]
    });
    fs::write(&config, document.to_string()).unwrap();
    let provider = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut length = None;
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).await.unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = Some(n.trim().parse::<usize>().unwrap());
            }
        }
        let mut buf = vec![0; length.unwrap()];
        reader.read_exact(&mut buf).await.unwrap();
        assert!(String::from_utf8(buf).unwrap().contains("fixture prompt"));
        let body = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hello\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        reader
            .get_mut()
            .write_all(response.as_bytes())
            .await
            .unwrap();
        // The second request deliberately receives no response.
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        socket.read_to_end(&mut request).await.unwrap();
        assert!(String::from_utf8(request).unwrap().contains("hang"));
    });
    let launch = Launch {
        binary: &binary,
        config: &config,
        root: &root,
        model: "local",
    };
    let mut session = Session::open(launch, DEADLINE).await.unwrap();
    let result = session
        .run("one", "fixture prompt", DEADLINE)
        .await
        .unwrap();
    assert_eq!(result.outcome, Outcome::Completed);
    assert_eq!(result.text, "hello");
    assert!(matches!(
        session.run("two", "hang", Duration::from_secs(1)).await,
        Err(Error::Interrupted)
    ));
    assert!(matches!(
        session.run("three", "do not replay", DEADLINE).await,
        Err(Error::Interrupted)
    ));
    tokio::time::timeout(Duration::from_secs(5), provider)
        .await
        .unwrap()
        .unwrap();
}
