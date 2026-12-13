# Shared and remote container environments

**Status: agreed product direction; implementation and acceptance are open.**
This task builds on the [container execution prototype](../design/11-container-execution.md).
The prototype currently owns containers per session, selects images from the
local Docker engine, and recreates the environment when a task changes between
Build and Plan. Docker Desktop smoke tests cover both workload architectures;
native Linux permission and isolation acceptance remains open.

## Goal

Make a development environment reusable across chats and optionally across
projects. Run it on the local machine or on a user-provided Linux host. The
environment owns the container lifecycle; a session uses the environment
assigned to its project. Keep the shared runtime, tool policy, and frontend
contracts from the [shared Engine task](17-shared-engine-bootstrap.md).

## Product rules

- **Project reuse is the default for projects using containers.** Sessions in
  the same project reuse its Build environment and caches. Retain a disposable
  per-session option for independent work. Local execution remains the default
  when no container environment is selected.
- **Several projects can explicitly share one environment.** This is one trust
  boundary: shell commands can access other projects visible inside the same
  container. Show this before binding a project. Use stable, validated workspace
  paths; changing the mount set may require a coordinated restart.
- **Plan uses a separate read-only workload.** Switching one session to Plan
  must not stop a shared Build workload. Authorize tools against the project,
  access mode, and current environment instance. Plan reads live files; Build
  may still change them. Snapshot semantics are outside this task.
- **Session lifetime and environment lifetime are independent.** Closing one
  chat releases its use of the environment. A managed environment may stop
  once idle and unused, keeping project files and explicitly persistent caches.
  Idle timeout and cache retention defaults remain to be decided. Environments
  created outside NXA are a later option and would not be stopped or removed
  by NXA on session close.

## Implementation stages

1. **Project-owned local environment.** Move lifecycle ownership out of a
   single chat while preserving the current per-session path. Start with one
   active Build task per shared environment. Establish how background
   processes, cancellation, timeouts, and uncertain outcomes affect other
   sessions before allowing concurrent Build tasks. Persist enough ownership
   information for restart reconciliation without acting on unrelated
   containers.
2. **Multi-project sharing and Plan.** Let users explicitly bind trusted
   projects to one managed Build environment. Give Plan its own read-only
   workload for the requested project. Coordinate mount changes, idle stop,
   and cleanup with active sessions. Invalidate old dispatch scopes after
   recreation.
3. **Web and desktop.** First expose the existing next-task Plan/Build
   selector in container-backed Web sessions using the current submit API.
   Then let Web bind projects to operator-configured environments and show
   local/remote location, effective run mode, network policy, and preparation
   or failure status. Keep Docker access and credentials on the host.
   Update the macOS launcher to honor the selected configuration; an
   unavailable container must not silently fall back to local execution.
4. **Remote managed pilot.** Connect by SSH to a user-selected Linux host
   running the managed execution service. Verify host identity, use an
   operator-authorized account, and keep Docker local to that host. Store
   project files on the remote host and bind the remote workspace into the
   workload; keep the UI, chat history, and model calls local. Negotiate
   protocol compatibility and report disconnection, cancellation, and uncertain
   effects explicitly. Never retry a mutation whose outcome is unknown.
5. **Distribution and release acceptance.** Publish approved, versioned
   gateway and base workload images for arm64 and amd64 after provenance
   review and native Linux acceptance. Add a version-compatible install and
   diagnostic flow. Evaluate Node and Python profiles after the base workflow
   works end to end.

Cloud resource provisioning and billing, provider-specific integrations,
attaching to existing containers, local/remote file synchronization, and
development-server previews are follow-on work. The remote pilot can use an
existing cloud VM or workstation without provisioning it.

## Acceptance

- Local and disposable session execution still work. Two chats in the same
  container project reuse one Build environment; closing either leaves the
  other's environment intact.
- Explicitly shared projects use the configured workspace paths. A Plan task
  cannot write or run commands and does not interrupt Build. Stale scopes are
  rejected after recreation.
- Idle stop, restart reconciliation, and injected cleanup failures preserve
  ownership evidence. Cancellation and connection loss distinguish confirmed
  termination from uncertainty; no foreign container is removed.
- Web Plan/Build submits the existing mode field, shows preparation or
  actionable failure, and preserves the chosen environment. A remote pilot
  can read, edit, and run commands in the remote workspace without local
  filesystem access or a publicly exposed Docker management port.
- Record native Linux UID/GID and workspace permission results, online and
  offline isolation results, and end-to-end smoke results for the supported
  platforms and image architectures before presenting this as a supported
  isolation boundary.
