//! Dedicated Unix server profile. Only the launching operator defines peers,
//! their executable paths, data disclosure rights and single project/model.
mod approval;
mod checkpoint;
mod composition;
mod control;
mod ports;
mod rewind;
mod transport;

use super::Server;
pub(super) use checkpoint::{Workspace, operator};
use nxa_extensions::control::{ConnectionGrant, ExtensionControl, GrantSpec, Operation};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use transport::{Channel, Peer};

const LIMIT: usize = 1_048_576;
const MAX_ID: u64 = 9_007_199_254_740_991;
const TTL: Duration = Duration::from_secs(600);
const INVALID: &str = "invalid dedicated peer binding";
const PORTS: &[&str] = &["provider.stream.v1", "tool.invoke.v1", "backend.execute.v1"];
const COMPOSE: &[&str] = &[
    "context.contribute.v1",
    "context.read.v1",
    "review.result.v1",
    "profile.constraints.v1",
    "skill.contribute.v1",
];
const APPROVAL: &str = "approval.decision.v1";
const REWIND: &str = "history.rewind.v1";

fn fields(value: &Value, allowed: &[&str]) -> Result<(), &'static str> {
    if value
        .as_object()
        .is_some_and(|map| map.keys().all(|k| allowed.contains(&k.as_str())))
    {
        Ok(())
    } else {
        Err(INVALID)
    }
}

fn label(value: &Value) -> Result<&str, &'static str> {
    value
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .ok_or(INVALID)
}

fn valid_installation(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

struct Binding {
    principal: String,
    installation: String,
    epoch: u64,
    model: String,
    capabilities: BTreeSet<String>,
    connection: String,
    expires: Instant,
}

pub(crate) struct BindingControl {
    principal: String,
    installation: String,
    peer: Arc<transport::Peer>,
}

impl BindingControl {
    pub(crate) fn matches(&self, principal: &str, installation: &str) -> bool {
        self.principal == principal && self.installation == installation
    }

    pub(crate) fn revoke(&self) -> bool {
        self.peer.revoke()
    }
}

pub(crate) struct Launch {
    control: Arc<ExtensionControl>,
    channels: Vec<(Channel, Option<ConnectionGrant>)>,
}

impl Launch {
    pub(crate) fn start(self, server: &Arc<Server>) -> Result<(), &'static str> {
        for (channel, owner) in self.channels {
            channel.start(server, self.control.clone(), owner)?;
        }
        Ok(())
    }
}

fn operation(cap: &str) -> Option<Operation> {
    if cap == "run.lifecycle.v1" {
        return Some(Operation::RunLifecycle);
    }
    Operation::parse(cap.strip_suffix(".v1")?).filter(|op| *op != Operation::RunLifecycle)
}

pub(crate) fn install(server: &mut Server, raw: &str) -> Result<Launch, &'static str> {
    if server.auth_token.is_none() || server.desktop_launcher || server.catalog_root().is_none() {
        return Err("dedicated authenticated server with an explicit local project required");
    }
    let config = nxa_validation::parse_document_object(raw, 65_536).map_err(|_| INVALID)?;
    fields(&config, &["provider", "model", "bindings"])?;
    let provider = label(&config["provider"])?;
    let model = label(&config["model"])?;
    let bindings = config["bindings"]
        .as_array()
        .filter(|b| (1..=5).contains(&b.len()))
        .ok_or(INVALID)?;
    let control = Arc::new(ExtensionControl::new());
    let mut channels = Vec::new();
    let mut installations = BTreeSet::new();
    let mut roles = BTreeSet::new();
    let mut composer = None;
    let mut decisions = None;
    let mut controls = Vec::new();
    let expires = Instant::now() + TTL;
    for spec in bindings {
        fields(
            spec,
            &[
                "principal",
                "installation",
                "epoch",
                "executable",
                "capabilities",
                "ports",
            ],
        )?;
        let principal = label(&spec["principal"])?;
        let installation = spec["installation"]
            .as_str()
            .filter(|s| valid_installation(s))
            .ok_or(INVALID)?;
        if !installations.insert(installation) {
            return Err(INVALID);
        }
        let epoch = spec["epoch"]
            .as_u64()
            .filter(|n| (1..=MAX_ID).contains(n))
            .ok_or(INVALID)?;
        let caps = spec["capabilities"]
            .as_array()
            .filter(|a| (1..=32).contains(&a.len()))
            .ok_or(INVALID)?;
        let mut capabilities = BTreeSet::new();
        let mut operations = BTreeSet::new();
        let mut role = None;
        for name in caps {
            let cap = name.as_str().ok_or(INVALID)?;
            let kind = if let Some(op) = operation(cap) {
                operations.insert(op);
                "controller"
            } else if COMPOSE.contains(&cap) {
                "composition"
            } else if cap == APPROVAL {
                "approval"
            } else if cap == PORTS[0] {
                "provider"
            } else if PORTS.contains(&cap)
                || matches!(cap, checkpoint::CAPTURE | checkpoint::RESTORE)
            {
                "tools"
            } else {
                return Err(INVALID);
            };
            if role.replace(kind).is_some_and(|prev| prev != kind)
                || !capabilities.insert(cap.to_owned())
            {
                return Err(INVALID);
            }
        }
        let role = role.ok_or(INVALID)?;
        if !roles.insert(role)
            || matches!(role, "provider" | "tools") != spec.get("ports").is_some()
        {
            return Err(INVALID);
        }
        let owner = if role == "controller" {
            if (operations.contains(&Operation::RunLifecycle)
                && !operations.contains(&Operation::RunObserve))
                || (operations.contains(&Operation::QueueAdd)
                    && !operations.contains(&Operation::RunSubmit))
            {
                return Err(INVALID);
            }
            if capabilities.contains(REWIND)
                && (!operations.contains(&Operation::SessionInspect)
                    || !operations.contains(&Operation::SessionHistory)
                    || !server.session_store.as_ref().is_some_and(|s| s.indexed()))
            {
                return Err(INVALID);
            }
            Some(
                control
                    .issue_connection(GrantSpec {
                        principal: principal.into(),
                        installation: installation.into(),
                        generation: epoch,
                        project: "default".into(),
                        models: vec![model.into()],
                        operations,
                        max_sessions: 8,
                        max_runs: 32,
                        expires_ms: TTL.as_millis() as u64,
                    })
                    .map_err(|_| INVALID)?,
            )
        } else {
            None
        };
        let connection = match &owner {
            Some(owner) => owner.connection().to_owned(),
            None => format!(
                "peer-{:032x}",
                u128::from_be_bytes(super::session_entropy().map_err(|_| INVALID)?)
            ),
        };
        let binding = Binding {
            principal: principal.into(),
            installation: installation.into(),
            epoch,
            model: model.into(),
            capabilities,
            connection,
            expires,
        };
        let executable = spec["executable"].as_str().ok_or(INVALID)?;
        let root = server
            .catalog_root()
            .ok_or(INVALID)?
            .canonicalize()
            .map_err(|_| INVALID)?;
        if std::path::Path::new(executable).starts_with(root) {
            return Err(INVALID);
        }
        let channel = Channel::open(executable, binding, owner.as_ref())?;
        let peer = channel.peer.clone();
        controls.push(BindingControl {
            principal: principal.to_owned(),
            installation: installation.to_owned(),
            peer: peer.clone(),
        });
        match role {
            "provider" | "tools" => {
                if role == "tools"
                    && !matches!(server.tools_mode, super::ToolsMode::RealFiles { .. })
                {
                    return Err("external tools require an explicit strict local project");
                }
                ports::install(server, peer, &spec["ports"])?;
                if role == "tools" && server.host_backend.is_none() {
                    return Err(INVALID);
                }
            }
            "composition" => {
                if peer.has("profile.constraints.v1") {
                    composition::install_profiles(server, peer.clone())?;
                }
                composer = Some(peer);
            }
            "approval" => decisions = Some(peer),
            _ => {}
        }
        channels.push((channel, owner));
    }
    if roles.contains("provider")
        && !server
            .host_providers
            .get(provider)
            .is_some_and(|(id, _)| id == model)
    {
        return Err(INVALID);
    }
    server.peer_target = Some((provider.into(), model.into()));
    server.peer_controls = controls;
    server.set_extension_control(control.clone());
    if let Some(peer) = decisions {
        server.peer_decisions = Some(Arc::new(move |_, runtime| {
            approval::compose(runtime, peer.clone())
        }));
    }
    server.set_runtime_composer(Arc::new(move |session, mut runtime| {
        if let Some(peer) = &composer {
            runtime = composition::compose(session, runtime, peer.clone());
        }
        runtime
    }));
    let execution = server.execution_report();
    // At most one controller is allowed. Start it last, preserving callback order.
    if let Some(index) = channels.iter().position(|(_, owner)| owner.is_some()) {
        channels[index..].rotate_left(1);
    }
    for (channel, _) in &mut channels {
        channel.ready(&execution)?;
    }
    Ok(Launch { control, channels })
}
