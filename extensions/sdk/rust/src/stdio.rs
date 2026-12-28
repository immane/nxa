use crate::run::{Pending, accepted, id, identifier};
use crate::{Error, Observation, RunResult, schema};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};
use tokio::time::timeout;

const MAX_FRAME: usize = 1_048_576;

/// Explicit operator-selected paths. The child inherits the host environment.
pub struct Launch<'a> {
    pub binary: &'a Path,
    pub config: &'a Path,
    pub root: &'a Path,
    pub model: &'a str,
}

struct Pipe {
    child: Child,
    output: BufReader<ChildStdout>,
}

async fn read_frame(input: &mut (impl AsyncBufRead + Unpin)) -> Result<Value, Error> {
    let mut bytes = Vec::new();
    let n = input
        .take(MAX_FRAME as u64)
        .read_until(b'\n', &mut bytes)
        .await?;
    if n == 0 {
        return Err(Error::Interrupted);
    }
    if bytes.pop() != Some(b'\n') {
        return Err(if n == MAX_FRAME {
            Error::Limit
        } else {
            Error::Protocol
        });
    }
    let frame = schema::parse(&bytes)?;
    if frame["v"] != 1 {
        return Err(Error::Protocol);
    }
    Ok(frame)
}

impl Pipe {
    async fn send(&mut self, fields: Value) -> Result<(), Error> {
        let mut bytes = serde_json::to_vec(&fields).map_err(|_| Error::Protocol)?;
        bytes.push(b'\n');
        if bytes.len() > MAX_FRAME {
            return Err(Error::Limit);
        }
        let stdin = self.child.stdin.as_mut().ok_or(Error::Interrupted)?;
        stdin.write_all(&bytes).await?;
        Ok(())
    }

    async fn receive(&mut self) -> Result<Value, Error> {
        read_frame(&mut self.output).await
    }

    async fn handshake(&mut self, root: &str, model: &str) -> Result<String, Error> {
        self.send(json!({"v":1,"kind":"hello","protocol":{"min":1,"max":1},"client":"nxa-rust/1"}))
            .await?;
        let ready = self.receive().await?;
        if ready["kind"] != "ready"
            || ready["protocol"] != 1
            || ready["workspace"]["root"] != root
            || ready["workspace"]["execution"] != "local"
            || ready["limits"]["max_frame_bytes"] != MAX_FRAME
        {
            return Err(Error::Protocol);
        }
        let features = ready["capabilities"].as_array().ok_or(Error::Protocol)?;
        if !features.iter().all(Value::is_string) {
            return Err(Error::Protocol);
        }
        for capability in [
            "sessions",
            "submit",
            "submit-read-only",
            "cancel",
            "snapshot",
        ] {
            if !features.iter().any(|v| v == capability) {
                return Err(Error::Unsupported);
            }
        }
        self.send(
            json!({"v":1,"kind":"request","op":"session.create","id":"create","model":model}),
        )
        .await?;
        let frame = self.receive().await?;
        let result = accepted(&frame, "create")?;
        if result["model"] != model || result["helpers"] != false {
            return Err(Error::Protocol);
        }
        Ok(id(&result["session"])?.to_owned())
    }

    async fn submit(
        &mut self,
        session: &str,
        model: &str,
        request: &str,
        input: &str,
        mut observe: impl FnMut(&str, Observation),
    ) -> Result<RunResult, Error> {
        self.send(
            json!({"v":1,"kind":"request","op":"submit","id":request,"request":request,
            "session":session,"input":input,"profile":"plan","read_only":true}),
        )
        .await?;
        let mut pending = Pending::default();
        let result = loop {
            let result = pending.push(&self.receive().await?, session, model, request)?;
            pending.publish(&mut observe);
            if let Some(result) = result {
                break result;
            }
        };
        self.send(
            json!({"v":1,"kind":"request","op":"snapshot","id":"snapshot",
            "request":"snapshot","run":result.run}),
        )
        .await?;
        result.confirm(&self.receive().await?, session)?;
        Ok(result)
    }

    async fn close(mut self) -> Result<(), Error> {
        // EOF cancels even a submit whose acknowledgement has not arrived.
        drop(self.child.stdin.take());
        drop(self.output);
        match timeout(Duration::from_secs(5), self.child.wait()).await {
            Ok(status) => {
                if status?.success() {
                    Ok(())
                } else {
                    Err(Error::Interrupted)
                }
            }
            Err(_) => {
                self.child.kill().await?;
                Err(Error::Interrupted)
            }
        }
    }
}

/// A private, local, read-only session. Requires a Tokio runtime with I/O and time.
pub struct Session {
    id: String,
    model: String,
    pipe: Option<Pipe>,
}

impl Session {
    pub async fn open(launch: Launch<'_>, deadline: Duration) -> Result<Self, Error> {
        let Launch {
            binary,
            config,
            root,
            model,
        } = launch;
        if !binary.is_absolute() || !config.is_absolute() || !root.is_absolute() || model.is_empty()
        {
            return Err(Error::Protocol);
        }
        let root = root.canonicalize()?;
        let root = root.to_str().ok_or(Error::Protocol)?;
        let mut child = Command::new(binary)
            .args(["headless", "--stdio", "--config"])
            .arg(config)
            .args([
                "--tools-root",
                root,
                "--strict-tools",
                "--network",
                "disabled",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let output = BufReader::new(child.stdout.take().ok_or(Error::Interrupted)?);
        let mut pipe = Pipe { child, output };
        let id = match timeout(deadline, pipe.handshake(root, model))
            .await
            .unwrap_or(Err(Error::Interrupted))
        {
            Ok(id) => id,
            Err(error) => {
                let _ = pipe.close().await;
                return Err(error);
            }
        };
        Ok(Self {
            id,
            model: model.to_owned(),
            pipe: Some(pipe),
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// A cancelled future or a failure after dispatch permanently closes the channel.
    pub async fn run(
        &mut self,
        request: &str,
        input: &str,
        deadline: Duration,
    ) -> Result<RunResult, Error> {
        self.run_observed(request, input, deadline, |_, _| {}).await
    }

    /// Observe an adopted run. Callbacks must not block; only a successful
    /// return confirms the final snapshot, even after a `Finished` observation.
    pub async fn run_observed(
        &mut self,
        request: &str,
        input: &str,
        deadline: Duration,
        observe: impl FnMut(&str, Observation),
    ) -> Result<RunResult, Error> {
        if !identifier(request) || input.is_empty() {
            return Err(Error::Protocol);
        }
        if input.len() > 65_536 {
            return Err(Error::Limit);
        }
        let mut pipe = self.pipe.take().ok_or(Error::Interrupted)?;
        match timeout(
            deadline,
            pipe.submit(&self.id, &self.model, request, input, observe),
        )
        .await
        .unwrap_or(Err(Error::Interrupted))
        {
            Ok(result) => {
                self.pipe = Some(pipe);
                Ok(result)
            }
            Err(error) => {
                let _ = pipe.close().await;
                Err(error)
            }
        }
    }

    /// Close stdin and reap the owned child, allowing five seconds for shutdown.
    pub async fn close(mut self) -> Result<(), Error> {
        self.pipe.take().ok_or(Error::Interrupted)?.close().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frame_bound_includes_newline_and_leaves_next_frame_intact() {
        let mut bytes = br#"{"v":1}"#.to_vec();
        bytes.resize(MAX_FRAME - 1, b' ');
        bytes.extend_from_slice(b"\n{\"v\":1,\"next\":true}\n");
        let mut input = bytes.as_slice();
        read_frame(&mut input).await.unwrap();
        assert_eq!(read_frame(&mut input).await.unwrap()["next"], true);
        assert!(matches!(
            read_frame(&mut input).await,
            Err(Error::Interrupted)
        ));
        bytes[MAX_FRAME - 1] = b' ';
        assert!(matches!(
            read_frame(&mut bytes.as_slice()).await,
            Err(Error::Limit)
        ));
    }

    #[tokio::test]
    async fn rejects_ambiguous_or_unterminated_frames() {
        for mut input in [
            b"{\"v\":1,\"v\":1}\n".as_slice(),
            b"{\"v\":1}",
            b"{\"v\":2}\n",
            b"\xff\n",
        ] {
            assert!(matches!(read_frame(&mut input).await, Err(Error::Protocol)));
        }
    }
}
