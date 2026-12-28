# Rust SDK

`nxa-sdk` is an experimental Rust client for [extension control](../../../docs/contracts/07-extension-control.md).
It has its own Cargo workspace and lockfile. Use a path dependency on the
checkout; keep `extensions/protocol/` alongside `extensions/sdk/` for the
[shared schema](../../protocol/v1.schema.json). No host crate is linked.

```toml
[dependencies]
nxa-sdk = { path = "extensions/sdk/rust" }
tokio = { version = "1", features = ["macros", "rt"] }
```

## Private Headless session

Run from a trusted host with an absolute executable, configuration and
workspace path. The child inherits the host environment. Use a disposable
environment or scoped provider credentials, never a command supplied by
a model. Enable Tokio I/O and time when building a runtime manually.

```rust,no_run
use nxa_sdk::{Launch, Outcome, Session};
use std::{path::Path, time::Duration};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), nxa_sdk::Error> {
    let launch = Launch {
        binary: Path::new("/opt/nxa/bin/nxa"),
        config: Path::new("/home/me/.config/nxa/config.json"),
        root: Path::new("/home/me/project"),
        model: "local", // configured model ID
    };
    let mut session = Session::open(launch, Duration::from_secs(10)).await?;
    let result = session.run("plan-1", "Outline a test plan.", Duration::from_secs(60)).await?;
    session.close().await?;
    if result.outcome == Outcome::Completed {
        println!("{}", result.text);
    }
    Ok(())
}
```

Each submission is read-only, with strict tools and tool networking
disabled. The single-turn text profile checks the workspace, negotiated
features, event sequence, run identity and final snapshot. It rejects
approvals, tool activity, additional model turns and unknown events.
Provider access is separate from tool networking.

Use `run_observed` to receive `(run_id, Observation)` progress after the
submit reply matches the events. Only the returned result confirms the
snapshot. Use a distinct request ID per run. A run timeout closes stdin, permits up to
five seconds for cleanup and then kills and reaps the child if needed.
Dropping an in-flight future kills the private child and prevents reuse.
Call `close` to wait for normal exit. Interruption is not rollback; the SDK
does not retry submissions.

## Scoped HTTP/SSE

Use `http::HttpClient` with a trusted host that explicitly enables the
scoped adapter. Supply `http::Transport` or a closure that sends the exact
loopback request, with deadlines, no redirects and no ambient credentials.
Return `http::Response` with a streaming `std::io::Read` body. Treat request
headers as secrets. Never use the operator bearer.

```rust
use nxa_sdk::http::{HttpClient, Options, Transport};

fn connect<T: Transport>(transport: T, grant: &str, installation: &str)
    -> Result<HttpClient<T>, nxa_sdk::Error>
{
    let options = Options::new("http://127.0.0.1:8471", grant, installation);
    let mut client = HttpClient::new(transport, options)?;
    client.discover()?;
    Ok(client)
}
```

Discovery gates session creation, submission, observation, snapshots,
cancellation, queueing, steering and explicit restoration. `observe` checks
the grant epoch, session, run and event ordering. Stopping observation
does not cancel the run. Use `cancel` for that purpose.

See [development tests](../../../docs/testing.md#normal-workflow) for the
shared fixtures and loopback test against the real CLI.
