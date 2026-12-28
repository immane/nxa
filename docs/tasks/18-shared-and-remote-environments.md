# Shared and remote container environments

**Status: partial implementation; acceptance is open.**
This task builds on the [container execution prototype](../design/11-container-execution.md).
The default prototype owns containers per session, selects images from the
local Docker engine, and recreates the environment when a task changes between
Build and Plan. Docker Desktop smoke tests cover both workload architectures;
native Linux permission and isolation acceptance remains open.

**0.4.2-beta.1:** The [server allocation preview](../../extensions/apps/container/README.md#server-allocation-preview)
adds opt-in Shared and Dedicated allocation, same-root session reuse, exclusive
run leases, and last-user cleanup.

**0.4.2-beta.2:** Managed server allocations support explicit additional
project mounts and an independent read-only Plan workload. The primary
workspace and grants are fixed at startup for all chats. Per-chat project
selection, live grant changes and frontend controls remain follow-on work.
The product rules below describe the target behavior.

**0.4.2-beta.3:** Container-backed Web sessions choose Build or Plan for the
next task; Plan uses the managed read-only workload. The project settings page
reports the allocation, tool network and extra mount names from `/projects`.
No host paths are reported in container mode. The macOS launcher no longer
forces local execution once a project is open. The default authenticated
container server uses the local project catalog and shares a Dedicated
workload per canonical root, with concurrent session leases.

## Goal

Give projects three choices: **Local**, **Shared Container**, and **Dedicated
Container**. Shared and Dedicated are allocation policies for the same
container backend. The backend owns container lifetimes; a session uses the
allocation selected for its project. Keep the shared runtime, tool policy, and
frontend contracts from the [shared Engine task](17-shared-engine-bootstrap.md).
Start with local Docker; remote execution on a user-provided host is a later
stage.

## Product rules

- **Local remains the default until container execution is selected.** Dedicated
  is the default server allocation. It reserves a Build workload for
  one project; its sessions still reuse it. Dedicated may override the image,
  network policy, and resource limits. Keep the existing disposable
  per-session path compatible during migration.
- **Shared projects form one trust domain.** Each project has its own
  working directory and Agent context. File tools enforce the current
  project's scope and explicit grants. Shell commands start in the current
  project but can read or modify other mounted projects wherever filesystem
  permissions allow. File-tool grants do not restrict Shell access. Make
  this clear when a project joins Shared; use Dedicated when projects need
  filesystem separation. Toolchains, caches, and disposable writable state
  may be shared.
- **Dedicated separates projects through mounts.** Mount only the current
  project and explicitly authorized extra directories. Extra mounts honor
  read-only or read/write access for both file tools and Shell. Removing an
  extra mount must invalidate old dispatch scopes and end any running
  access through that mount before revocation is reported complete.
- **Cross-project file-tool grants name the target and its access mode.**
  Dispatch checks the current grant and environment instance. Revoking a
  grant invalidates the affected file-tool scopes. In Shared, revoking a
  file-tool grant does not remove a project's mount or restrict Shell.
- **Routine Build operations within the workload's permissions do not require
  approval.** Rebuilding removes disposable state and preserves host project
  files. Both allocations retain the host boundary: only authorized host
  directories are mounted, and neither allocation grants root access or
  access to the host Docker socket.
- **Plan uses a separate read-only workload.** Switching one session to Plan
  must not stop a shared Build workload. Authorize tools against the project,
  access mode, and current environment instance. Plan reads live files; Build
  may still change them. Snapshot semantics are outside this task.
- **Session lifetime and container lifetime are independent.** Closing one
  chat releases its use of the environment. A managed environment may stop
  once idle and unused, keeping project files and explicitly persistent caches.
  Idle timeout and cache retention defaults remain to be decided. Environments
  created outside NXA are a later option and would not be stopped or removed
  by NXA on session close.

## Workspace storage and delivery plan

Keep execution location, container allocation, and workspace storage independent.
Workspace preparation supplies validated paths and access modes to the existing
container manager. The manager continues to own workload creation, run leases,
Plan/Build separation, and cleanup. Rebuilding a container must not discard
the only copy of unexported work.

| Workspace | Source of files | How edits reach the user |
| --- | --- | --- |
| Direct (current) | Explicit host directory mounts | Edits affect the host working tree immediately. |
| Managed (proposed) | Import a project into NXA-owned storage outside the disposable workload. | Review a diff and apply selected changes. Detect conflicting host edits before writing back. |
| Git (proposed) | Clone or check out a repository in a managed workspace. | Return a diff, commit, or pull request. |

### Proposed milestones

- **0.4.2-beta.2 closeout:** The eight-extra-project cap has been removed.
  `host_list` on `/workspace/@projects` pages through granted paths and modes.
  Distinguish registered projects, mounted directories, and the current project.
  Do not impose a fixed project count or silently truncate grants. Keep tool
  descriptions bounded and discover authorized paths on demand. Avoid pairwise
  directory comparisons for large mount sets. Test more than eight grants,
  late duplicate and nested paths, read-only enforcement, and actionable
  failures when host or runtime limits are reached.
- **0.4.2-beta.3:** Container sessions resolve the same project catalog, and
  sessions in one project share a Build container concurrently. Web sessions
  choose Build or Plan for the next task. Settings → Execution exposes the
  backend, local policy, network, allocation, per-project mounts, images and
  Docker limits, then restarts the service from the embedded app; the macOS
  launcher persists those options and refuses invalid ones. The launch
  environment accepts `NXA_CONTAINER_MOUNTS` for catalog IDs and
  `NXA_CONTAINER_LIMITS` for CPU, memory and process budgets. Keep release
  blocked pending feature parity, including delegation, plugins and MCP,
  native Linux isolation acceptance, clean shutdown, and end-to-end desktop
  restart and session-resume checks.
- **0.4.2-beta.4:** Allow operators to authorize workspace roots explicitly.
  Select projects beneath an already mounted root without recreating the
  workload. Shell can see the entire root, including unregistered siblings.
  Never infer permission to mount a parent from individual project grants.
  Keep individual mounts for narrower access.
- **0.4.3:** Evaluate Managed and Git workspaces. A pre-mounted storage root
  allows importing a project while the workload is running. Verify project
  identity and check for local changes before reusing an existing copy.
  Continuous two-way synchronization is deferred.
- **0.4.4:** Pilot remote execution over SSH using a remote workspace.

These version targets are provisional. The stages below describe the broader
implementation and acceptance requirements.

The separate [container MCP proposal](19-container-mcp.md) would reuse this
allocation and workspace model. It is not a prerequisite for local or remote
container execution.

## Implementation stages

1. **Define project paths and mounts.** Give each Shared project a validated,
   stable work directory and enforce the project scope in file tools. Keep
   Dedicated mounts limited to the selected project and authorized extras.
   Verify the mount boundaries on native Linux and Docker Desktop.
2. **Local allocation and lifecycle.** Reuse one lifecycle implementation for
   Shared and Dedicated. Use validated, stable workspace paths and coordinate
   mount changes, idle stop, and rebuild with active tasks. Start with one
   active Build task per allocation. Track background processes,
   cancellation, timeouts, and uncertain effects before allowing concurrency.
   Persist ownership for restart reconciliation. Start Plan's separate
   read-only workload on demand; mode changes must not tear down Build or
   invalidate unrelated sessions. Recheck the current capacity limits with
   Shared, Dedicated, and Plan workloads present.
3. **Web, TUI, and desktop.** First expose the existing next-task Plan/Build
   selector in container-backed Web sessions using the current submit API.
   Then add the three project execution choices, operator-authorized workspace
   selection, and cross-project grants. Explain Shell access to other mounted
   projects when selecting Shared. Show the selected allocation, effective
   run mode, network policy, and preparation or failure status.
   Offer corresponding TUI startup options while keeping existing invocations
   compatible. Keep Docker access and credentials on the host.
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

- Local and disposable session execution still work. Two Shared projects reuse
  one managed Build workload. A Dedicated project uses a separate workload
  reused by its own sessions. Closing one chat leaves other chats' allocations
  intact.
- In Shared, Shell and file tools default to the selected project. File tools
  reject out-of-scope paths and writes through read-only grants. Shell can
  access other mounted projects as permitted by the filesystem, and the UI
  discloses this when selecting Shared.
- In Dedicated, Shell and its descendants cannot access unmounted projects
  through the filesystem or write to read-only extra mounts. Revoked grants
  and stale scopes fail after revocation or recreation; removing a Dedicated
  mount ends any running access through it.
- Plan cannot write or run commands and does not interrupt Build. Rebuilding
  clears disposable state while keeping host project files.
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
