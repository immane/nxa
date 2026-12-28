//! The host still owns authorization, the tool revisions, and mode/run leases.
use super::{Reply, Request, client};
use crate::allocation::{ProjectMount, validate_projects};
use crate::workload::{Environment, OwnedPortKind};
use crate::{ContainerError, validate_image_reference};
use nxa_core::{
    ApprovedScope, BackendState, EffectState, Evidence, ExecutionStatus, ToolCall, ToolContext,
    ToolOutcome,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const UNAVAILABLE: ContainerError = ContainerError::WorkloadPreparation(
    "container backend missing, incompatible or unavailable; check NXA_CONTAINER_BACKEND",
);

pub(crate) fn resolve(reference: &str) -> Result<String, ContainerError> {
    let client = client::shared().map_err(|_| UNAVAILABLE)?;
    let request = Request::Resolve {
        reference: reference.to_owned(),
    };
    match client.request(request, Instant::now() + Duration::from_secs(25), || false) {
        Ok(Reply::Resolved { image }) if image.starts_with("sha256:") => {
            validate_image_reference(&image)?;
            Ok(image)
        }
        Ok(Reply::Refused) => Err(ContainerError::InvalidImage),
        _ => {
            client.invalidate();
            Err(UNAVAILABLE)
        }
    }
}

pub(crate) struct Remote {
    client: Arc<client::Client>,
    slot: Option<u64>,
    scope: ApprovedScope,
    read_only: bool,
    unavailable: AtomicBool,
}

impl Environment for Remote {
    fn open(
        workspace: &Path,
        gateway: &str,
        workload: &str,
        settings: &nxa_config::ToolsSettings,
        read_only: bool,
        projects: &[ProjectMount],
    ) -> Result<Self, ContainerError> {
        validate_projects(workspace, projects)?;
        let backend = PathBuf::from(std::env::var_os("NXA_CONTAINER_BACKEND").ok_or(UNAVAILABLE)?);
        let home = std::env::var_os("HOME").and_then(|p| std::fs::canonicalize(p).ok());
        if !workspace.is_dir()
            || crate::workload::is_protected_workspace(workspace, home.as_deref())
            || backend.starts_with(workspace)
            || projects
                .iter()
                .any(|project| backend.starts_with(&project.root))
        {
            return Err(ContainerError::InvalidWorkspace);
        }
        // Slot numbers restart with the child. Never reuse an approval across a restart.
        let identity = crate::gateway::new_identity()?;
        let scope = ApprovedScope::new(format!("container:{}:/workspace", identity.name()))
            .map_err(|_| UNAVAILABLE)?;
        let client = client::shared().map_err(|_| UNAVAILABLE)?;
        let request = Request::Open {
            root: workspace.to_owned(),
            gateway: gateway.to_owned(),
            workload: workload.to_owned(),
            projects: projects.to_vec(),
            read_only,
            network: settings.network_access,
            list_entry_limit: settings.list_entry_limit,
            search_file_bytes: settings.search_file_bytes,
        };
        let slot =
            match client.request(request, Instant::now() + Duration::from_secs(300), || false) {
                Ok(Reply::Opened { slot }) if slot != 0 => slot,
                Ok(Reply::Refused) => {
                    return Err(ContainerError::WorkloadPreparation(
                        "backend rejected workspace or workload",
                    ));
                }
                _ => {
                    client.invalidate();
                    return Err(UNAVAILABLE);
                }
            };
        Ok(Self {
            client,
            slot: Some(slot),
            scope,
            read_only,
            unavailable: AtomicBool::new(false),
        })
    }

    fn read_only(&self) -> bool {
        self.read_only
    }
    fn scope(&self) -> &ApprovedScope {
        &self.scope
    }

    fn close(&mut self) -> Result<(), ()> {
        let Some(slot) = self.slot.take() else {
            return Ok(());
        };
        let deadline = Instant::now() + Duration::from_secs(45);
        if matches!(
            self.client
                .request(Request::Close { slot }, deadline, || false),
            Ok(Reply::Closed)
        ) {
            return Ok(());
        }
        self.client.invalidate();
        Err(())
    }

    fn state(&self, _: OwnedPortKind) -> BackendState {
        if self.unavailable.load(Ordering::Acquire) || !self.client.alive() {
            BackendState::Unavailable
        } else {
            BackendState::Ready
        }
    }

    fn invoke(&self, kind: OwnedPortKind, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        let output_limit = context.output_budget_bytes();
        let stopped = |status, message| {
            ToolOutcome::new(
                status,
                EffectState::NotStarted,
                Evidence::HostObserved,
                message,
                false,
            )
            .and_then(|o| o.enforce_budget(output_limit))
            .expect("validated tool budget")
        };
        if context.is_cancelled() {
            return stopped(
                ExecutionStatus::Cancelled,
                "container request cancelled before dispatch",
            );
        }
        let Some(deadline) = context.deadline() else {
            return stopped(ExecutionStatus::Failed, "container deadline required");
        };
        let timeout_ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis();
        if timeout_ms == 0 {
            return stopped(
                ExecutionStatus::TimedOut,
                "container request expired before dispatch",
            );
        }
        if self.state(kind) != BackendState::Ready || timeout_ms > 86_400_000 {
            return stopped(ExecutionStatus::Failed, "container request unavailable");
        }
        let request = Request::Call {
            slot: self.slot.expect("open while owner read lock held"),
            tool: call.tool().name().to_owned(),
            args: call.args().as_str().to_owned(),
            timeout_ms: timeout_ms as u64,
            output_limit,
        };
        match self
            .client
            .request(request, deadline, || context.is_cancelled())
        {
            Ok(Reply::Refused) => {
                if context.is_cancelled() {
                    return stopped(ExecutionStatus::Cancelled, "container request cancelled");
                }
                if Instant::now() >= deadline {
                    return stopped(ExecutionStatus::TimedOut, "container request expired");
                }
                return stopped(ExecutionStatus::Denied, "container request refused");
            }
            Ok(reply) => {
                if let Some((outcome, unavailable)) = decode(reply, output_limit) {
                    if unavailable {
                        self.unavailable.store(true, Ordering::Release);
                    }
                    return outcome;
                }
            }
            Err(_) => {}
        }
        self.client.invalidate();
        ToolOutcome::new(
            ExecutionStatus::Failed,
            EffectState::Unknown,
            Evidence::Uncertain,
            "container backend response lost; reconcile effects before retrying",
            false,
        )
        .and_then(|o| o.enforce_budget(output_limit))
        .expect("validated tool budget")
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        if self.close().is_err() {
            eprintln!("container backend cleanup unconfirmed; reconcile ownership records");
        }
    }
}

fn decode(reply: Reply, limit: usize) -> Option<(ToolOutcome, bool)> {
    let Reply::Outcome {
        status,
        effect,
        evidence,
        content,
        truncated,
        unavailable,
    } = reply
    else {
        return None;
    };
    if content.len() > limit {
        return None;
    }
    let status = match status.as_str() {
        "succeeded" => ExecutionStatus::Succeeded,
        "failed" => ExecutionStatus::Failed,
        "denied" => ExecutionStatus::Denied,
        "timed-out" => ExecutionStatus::TimedOut,
        "interrupted" => ExecutionStatus::Interrupted,
        "cancelled" => ExecutionStatus::Cancelled,
        _ => return None,
    };
    let effect = match effect.as_str() {
        "not-started" => EffectState::NotStarted,
        "known-applied" => EffectState::KnownApplied,
        "known-not-applied" => EffectState::KnownNotApplied,
        "unknown" => EffectState::Unknown,
        _ => return None,
    };
    let evidence = match evidence.as_str() {
        "host-observed" => Evidence::HostObserved,
        "plugin-reported" => Evidence::PluginReported,
        "uncertain" => Evidence::Uncertain,
        _ => return None,
    };
    if status == ExecutionStatus::Succeeded
        && (effect == EffectState::NotStarted || evidence == Evidence::Uncertain)
    {
        return None;
    }
    Some((
        ToolOutcome::new(status, effect, evidence, content, truncated).ok()?,
        unavailable,
    ))
}
