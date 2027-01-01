# Container execution prototypes and gateway checks

Default `0.7.0` release packages and `scripts/install.sh` omit the `container`
feature while keeping its source and tests. Enable it explicitly for
development with `--features container`; its supported distribution is planned
for restoration under Task 29.

## Server allocation preview

On Unix, `nxa-server --execution container` defaults to Dedicated allocation.
Authenticated sessions select the same project IDs as local execution.
The server resolves each ID through the existing catalog; registering a
project does not mount it in other projects' containers.

Shared reserves one slot per manager; Dedicated keys slots by canonical
project directory. Explicit `NXA_CONTAINER_ALLOCATION=shared` or a fixed
grant list retains the single-startup-workspace preview described below.
A conflicting primary root for Shared, image, network policy or tool budget
is rejected rather than silently changing an active allocation. Sessions
share writable state and may see processes left by earlier commands.
Only enable reuse within a single trust domain.

Each session holds its own run lease. Concurrent sessions can run commands
in the same workload. An uncertain dispatch can quarantine the whole workload,
affecting its peers. Managed Plan starts a separate read-only pair on demand,
so another chat can inspect live files without stopping Build. Plan cannot
execute commands. The two pairs consume both process capacity slots until
released; if no slot is free, Plan fails without replacing Build. Disposable
sessions still recreate the pair on mode changes.
Closing one chat does not interrupt another. The last session or outstanding
call releases the pair for cleanup. Uncertain cleanup still consumes capacity;
see the recovery procedure below. There is no persistent idle pool.

### Additional project grants (0.4.2-beta.2)

Set these variables in the server's launch environment, alongside the normal
container startup options. The example grants read access to `docs` and
read/write access to `api` in Build:

```sh
export NXA_CONTAINER_ALLOCATION=shared
export NXA_CONTAINER_PROJECTS='[{"name":"docs","root":"/projects/docs"},{"name":"api","root":"/projects/api","writable":true}]'
```

NXA imposes no fixed project count. The host environment, command-line size
and Docker resources still limit the mount set. If preparation fails with a
large configuration, reduce the mount set and restart. Use existing, canonical,
absolute directories and unique
names of 1–32 lowercase ASCII letters, digits, underscores or hyphens; `main`
is reserved. Duplicate, nested, protected and comma-containing paths are
rejected. Omit the variable for the original `/workspace` layout.

These are direct mounts: edits to writable files immediately affect the host
working tree. NXA does not import or synchronize a separate copy.
With grants, the primary directory is `/workspace/main`, the default for
relative file paths and Shell commands. Use absolute paths such as
`/workspace/api/src` for additional projects. Call `host_list` on the virtual
path `/workspace/@projects` to discover extra mounts and effective `ro`/`rw`
access. Follow the `next:` path for more entries. This listing is a file-tool
operation, not a directory visible to Shell. Both allocation policies mount
only the primary and explicit extras. All chats on this server receive the
same grants. Shell can access all mounted projects within their mount
permissions. Plan mounts all projects read-only. To change or revoke grants,
stop the server and confirm cleanup before restarting with the new list.

### Web controls (0.4.2-beta.3)

The composer mode chip now offers **Build** and **Plan** for the next task in
container-backed sessions. Plan dispatches through the managed read-only
workload, so it does not stop Build. The chip shows "Container" state from the
server; the choice applies to the next task only, and a restart is not needed.

Settings → Execution reports the effective allocation (Disposable session,
Managed Shared, or Managed Dedicated), tool network state, and extra mount
names with `rw`/`ro` access. Host paths are never reported in container mode.
Changing grants or images still requires restarting the server.

### macOS app

The desktop launcher requests real tools. The server uses the selected project
or the default `~/nxa-workspace` and resolves the configured execution mode.
If the configured container cannot
start, the app reports a stopped service and points at the log; it does not
retry with local execution.

In Settings → Execution choose Local or Container and the tool network policy.
Local supports automatic project tools or approval before edits and commands.
Container accepts local `sha256:` image IDs and pinned `repository@sha256:…`
references. The UI remembers the last active images if browser storage is available.

Dedicated is the default. Shared lets the startup workspace mount selected
catalog projects read-only or read/write. Its Shell can access every selected
mount. Sessions opened directly in other projects retain their own Dedicated
containers. Remove a grant and restart before deleting the mounted project.
For CLI launches, set `NXA_CONTAINER_ALLOCATION=shared` and
`NXA_CONTAINER_MOUNTS=project-1:ro,project-2:rw` instead of a fixed path list.
`NXA_CONTAINER_LIMITS=2:4:256` specifies CPU cores (1–64), memory in GiB
(1–256), and maximum processes (32–4096) per workload. Memory and swap
limits are equal. These limits apply separately to Build and Plan.

Finish running tasks first.
Choose Save and restart service and confirm the settings in the native dialog.
The launcher remembers the options in app preferences after the new server
is ready. A standalone browser shows the equivalent startup arguments for
the server operator. Preserve the project catalog and session store to reopen
saved conversations. Restart does not resume an in-flight command.

## Tool network selection

TUI/server tool networking defaults to enabled, using the existing experimental
gateway policy below. `--network disabled` or an operational
`defaults.tools.network_access: false` overlay starts the gateway with
`--network none`. Workloads still share that isolated namespace; local
`gateway.test` DNS and firewall readiness do not need external connectivity.
The worker protocol stays at v2 and carries file budgets only, not network
authority. Existing compatible gateway/worker images need no rebuild for this
switch. No host network, published ports, or host proxy/credential inheritance
is added. This does not disable the host's provider requests.

An opt-in check uses a cached immutable gateway image without pulling/building
or sending public traffic:

```sh
NXA_TEST_GATEWAY_IMAGE=sha256:<cached-gateway-image-id> \
  cargo nextest run -p nxa-container offline_gateway_and_shared_namespace \
  --run-ignored all --locked --offline
```

It checks offline readiness, the Docker `none` mode, absence of external IPv4
and default IPv6 routes, only loopback being up, and local DNS from a separate
capability-free container sharing the namespace. This passed on Docker Desktop;
it is not proof of native Linux isolation or of every outbound denial case.

## Online gateway prototype

This directory contains gateway and workload image prototypes plus opt-in
gateway checks. Container execution is selectable only in container-enabled
TUI/server builds with explicit startup options; it remains an unvalidated
prototype and is not an approved isolation boundary. The gateway runs in its own network namespace with
`NET_ADMIN` confined to that container. A workload shares that namespace with
`--cap-drop=ALL` and `no-new-privileges`; never grant `NET_RAW`, `NET_ADMIN`, or a
Docker socket. It must not start until gateway health/readiness succeeds. Docker
rejects `--dns 127.0.0.1` with `--network container:<id>`, so the workload instead
receives a read-only `/etc/resolv.conf` bind mount containing
`nameserver 127.0.0.1`.

The workload image recipe and pinned **linux/arm64** and **linux/amd64** inputs are
documented in [`workload/README.md`](workload/README.md). A smoke test on Docker
Desktop passed the keeper healthcheck and executed a Bash command as UID 1000
with `--network none`, a read-only rootfs, no capabilities, and no workspace
mount. This scope covers image startup and shell execution.

To exercise Build → Plan → Build against locally cached images, set
`NXA_TEST_GATEWAY_IMAGE` and `NXA_TEST_WORKLOAD_IMAGE` to immutable local image
IDs, and `NXA_TEST_CONTAINER_WORKSPACE` to a disposable absolute workspace. Run:

```sh
cargo nextest run -p nxa-container container_mode_switch_recreates_environment \
  --run-ignored all --locked --offline
```

The smoke test runs offline and checks that a fresh scope is required after
recreation, an old scope is denied, and list still works in Plan. This passed
with both architectures on Docker Desktop (amd64 under emulation); native
Linux workspace permission and isolation checks are still outstanding.

The gateway uses Docker's default `bridge`, not a per-session user-defined
bridge. In the observed Docker Engine configuration, cached-image containers on
default bridge receive the host resolver (`192.168.65.7`), while explicit
queries to `127.0.0.11` are refused. Containers on a user-defined bridge instead
get Docker embedded DNS at `127.0.0.11`, which the shared-namespace workload
could reach despite firewall rules. Default-bridge selection avoids that
observed bypass; it is engine-dependent and not a portable resolver isolation
guarantee. No ports are published. The Docker check assigns the dynamically
inspected bridge listener IP as an explicit blocked host/LAN CIDR and requires
that the control can reach it while workload access fails and the exact
`blocked_host_v4` counter increments.

Set `CHECK_LINUX_HOST_ISOLATION=1` to additionally exercise a real Linux Docker
host gateway. Before building or changing containers, this mode requires host
Linux, Docker context `default`, a nonempty local Unix-socket endpoint, and a
daemon not identified as Docker Desktop/LinuxKit; it also requires `ip`. A local
Unix socket can still front a proxy, so these checks cannot prove daemon
locality. It gathers all non-loopback IPv4 interface subnets and point-to-point
peers, route destinations and gateways (including multipath), and collapses
overlapping/adjacent CIDRs before blocking them along with the default bridge
gateway. Unsupported `nhid` routes and malformed/incomplete IP JSON fail closed.
A temporary Python listener binds only to that bridge gateway on an ephemeral
port: a regular bridge control must connect, while the shared-namespace workload
must be denied and increment the exact `blocked_host_v4` counter. The listener
has a bounded accept timeout and is stopped/joined during cleanup. This does
not modify host firewall state, publish ports, pull images, or make public
requests; public egress remains independently opt-in via
`CHECK_PUBLIC_EGRESS=1`. Native Linux host-isolation validation remains deferred
until this opt-in check is run on a supported native Linux Docker host.

The nftables input, output, and forward hooks default to drop; forwarding is
explicitly denied. Output allows established replies and TCP/UDP egress, while
blocking caller-supplied host/LAN IPv4 CIDRs before common non-global ranges.
Startup fails unless `GATEWAY_BLOCKED_IPV4_CIDRS` contains IPv4 CIDRs covering
every host and LAN network to protect. Generic RFC1918 ranges do not cover
publicly numbered LANs. All RFC1918 destinations are denied by the generic
non-global set. DNS listens only on `127.0.0.1`, and shared workloads use that
local dnsmasq. Docker-created NAT rules remain intact. IPv6 input and output are
explicitly dropped. DNS upstreams are Cloudflare public resolvers; DNS remains a
data-exfiltration channel. Allowed public endpoints can themselves proxy
traffic. This is not proof against every special-purpose registry allocation
or indirect relay.

On macOS, broad routes (`/8` or broader) attached to `utun` interfaces are
treated as VPN/exit-node routing rather than host/LAN subnets and are omitted
from the blocked-host set. Specific routes through a tunnel and all connected
interface networks remain blocked. This is necessary when an exit node installs
split-default routes; otherwise those routes can cover every public IPv4 address
and silently turn a network-capable task container into a networkless one. It
does not prove isolation against every tunnel implementation or publicly
numbered network behind a tunnel; validate the effective CIDRs and egress on the
actual host before relying on this policy.

Docker Desktop may synthesize public DNS answers in `198.18.0.0/15` and route
TCP through its host-side network proxy. The host detects Docker Desktop from
`docker info` and enables a narrow exception for that range on TCP ports 80 and
443 only. The configured host/LAN deny set is checked first; other RFC 2544
destinations and all non-TCP traffic to the synthetic range remain denied. The
exception is off for ordinary Docker Engine. This adapts the firewall to Docker
Desktop's synthetic routing and does not pass host proxy variables or credentials
into the gateway/workload.

Build workloads bind-mount the project source and overlay `/workspace/node_modules`
and `/workspace/.next` with private tmpfs mounts. Dependency installs therefore
use Linux binaries and Linux filesystem rename semantics without modifying or
reusing host `node_modules`; generated dependencies/build output are ephemeral
when the workload is removed. Source and lockfile changes remain on the workspace
bind mount. Plan workloads use a read-only bind without either overlay.

## Build and checks

The base must already be cached exactly as the pinned digest in
`check-docker.sh`. The build uses `--pull=false`; it downloads only the pinned
nftables and dnsmasq packages from the configured public Alpine repository. No
project code is uploaded.

```sh
python3 -m unittest -v extensions/apps/container/test_policy.py
extensions/apps/container/check-docker.sh
```

The separate workload image is a development prototype and is built from the
repository root (choose `linux/arm64` or `linux/amd64` for the local engine):

```sh
docker buildx build --platform linux/arm64 --load \
  -f extensions/apps/container/workload/Dockerfile \
  -t nxa-workload-prototype:dev .
```

Building or smoke-testing this image does not approve it for secure agent
sessions. Do not treat workspace mounts, worker dispatch, or successful runtime
startup as evidence of isolation; native Linux validation remains outstanding.

### Worker protocol compatibility

The host and workload worker now use protocol version **2**. Every request
includes mandatory `tools` budgets (`list_entry_limit` and `search_file_bytes`),
validated against the same hard ceilings as local tools. Missing or invalid
budgets and version-1 requests are rejected; older workers cannot silently ignore
configured reductions. Rebuild the workload image from the same revision as the
host using the command above, then select that rebuilt local image at startup.
Startup does not pull or rebuild images automatically. This protocol change
does not require rebuilding the gateway image and does not alter container
permissions or networking policy.

On a native Linux host only, an additional opt-in probe discovers interface and
route CIDRs, binds a temporary listener exclusively to the Docker bridge
gateway address, checks that an ordinary bridge container can reach it, and
checks that the shared-namespace workload is blocked by the exact host-CIDR
rule:

```sh
CHECK_LINUX_HOST_ISOLATION=1 extensions/apps/container/check-docker.sh
```

The opt-in preflight rejects Docker Desktop/LinuxKit, non-default contexts,
remote endpoints, and explicit Docker endpoint overrides before building or
creating test containers. A local Unix socket can still proxy another daemon,
so the operator must trust the selected socket. This probe exercises the
Docker bridge host address, not every upstream router or LAN destination.

Runtime checks require a Linux Docker Engine with usable nftables kernel
support. They test startup/readiness, shared-namespace workload hardening,
read-only resolver mount, local DNS answer, embedded resolver unreachability,
default-bridge listener connectivity and policy denial, and the drop-policy
forward hook. The default check makes no public HTTPS request. Set
`CHECK_PUBLIC_EGRESS=1` to add a request to `https://example.com/`; this is the
only public HTTPS probe (the image build may access the pinned public Alpine
package repository if its layer is uncached). No image pull is enabled. The listener test verifies
only the configured deny rule, not general host/LAN isolation or DNS rebinding
resistance.
Set `CHECK_NPM_REGISTRY=1` to additionally install the small public
`is-number@7.0.0` package into a temporary, read-only-rootfs `node:22-alpine`
container sharing the gateway namespace. npm lifecycle scripts are disabled;
the test uses no project or host credentials and requires the Node image to be
cached locally.

## Local container backend companion

The optional first-party companion distribution packages the standalone
`nxa-container-backend` executable separately from the main `nxa` release.
It is built only on explicit request from the `nxa-container` crate with the
`companion-server` feature; it is not uploaded by the release workflows, and
the default build and default execution mode are unchanged. Build the matching
host from the same revision with the `nxa-cli` features
`container-companion,session-tasks-internal`.

### Build the local archive

Pass one explicit output directory. The script builds natively for the current
macOS or Linux host (never cross-compiles), uses the existing
`release-package` profile on macOS or `release-linux-package` on Linux, and
runs Cargo with `--locked --offline`, `--no-default-features`,
`-p nxa-container`, `--features companion-server`, and
`--bin nxa-container-backend`. On macOS it ad hoc signs the built executable
and verifies it with `codesign`.

```sh
extensions/apps/container/package-backend.sh ./dist-backend
```

The script refuses to overwrite an existing
`nxa-container-backend-<version>-<target>.tar.gz` or its
`nxa-container-backend-<version>-<target>.tar.gz.sha256` sidecar. The archive
contains `bin/nxa-container-backend`, `LICENSE`, and `manifest.json`. The
manifest records schema `nxa.container-backend/1`, identity
`nxa-container-backend`, the crate version, Rust target, `system`/`machine`
architecture, build options, and the size, SHA-256, and mode of each packaged
file. Fixed gzip and tar metadata makes packaging identical for identical
inputs; it does not make compiler output or macOS ad hoc signatures
bit-reproducible across environments.

### Verify and install locally

The archive is a local build artifact, not a published, developer-signed, or
notarized download. The sidecar detects corruption; it does not establish
authenticity. Only install an archive obtained from a trusted build. Verify
the archive, inspect its identity, version, and architecture, and check every
file against the manifest before installing:

```sh
cd /trusted/build/output
name="nxa-container-backend-<version>-<target>"
shasum -a 256 -c "$name.tar.gz.sha256"
# On Linux, use:
#   sha256sum -c "$name.tar.gz.sha256"
scratch=$(mktemp -d)
tar -xzf "$name.tar.gz" -C "$scratch"
package="$scratch/$name"
python3 - "$package" <<'PY'
import hashlib, json, pathlib, sys
root = pathlib.Path(sys.argv[1])
if not __debug__:
    raise SystemExit("verification requires Python without -O")
manifest = json.loads((root / "manifest.json").read_text())
assert set(manifest["files"]) == {"LICENSE", "bin/nxa-container-backend"}
assert manifest["schema"] == "nxa.container-backend/1"
assert manifest["identity"] == "nxa-container-backend"
print(manifest["version"], manifest["target"], manifest["system"], manifest["machine"])
for name, metadata in manifest["files"].items():
    path = root / name
    assert path.is_file() and not path.is_symlink()
    data = path.read_bytes()
    assert len(data) == metadata["bytes"]
    assert hashlib.sha256(data).hexdigest() == metadata["sha256"]
    assert path.stat().st_mode & 0o777 == int(metadata["mode"], 8)
print("verified")
PY
```

Confirm the printed version matches the intended host build and that `target`,
`system`, and `machine` match the native host (`rustc -vV` and `uname -m`).
On macOS also run `codesign --verify --strict
"$package/bin/nxa-container-backend"` and `codesign -dv
"$package/bin/nxa-container-backend"`; the expected signature is ad hoc,
which checks integrity only and provides no developer identity.

Install the executable into a versioned, trusted directory outside every
workspace, owned by root or the invoking user, with no group or world write
permission on the executable or its parent directories. Use a canonical path:
do not install through or keep symlinks in the trusted path, and do not place
it in a project, mount, download, or shared writable directory.

```sh
# Root-owned example:
versioned="/usr/local/libexec/nxa/container-backend/$name"
sudo install -d -o root -g root -m 0755 "$versioned"
sudo install -o root -g root -m 0755 "$package/bin/nxa-container-backend" \
  "$versioned/nxa-container-backend"

# Or user-owned example:
versioned="$HOME/.local/libexec/nxa/container-backend/$name"
install -d -m 0755 "$versioned"
install -m 0755 "$package/bin/nxa-container-backend" \
  "$versioned/nxa-container-backend"
```

Check the executable and every ancestor directory with `ls -ld` or
`namei -l`, confirm `realpath` returns the exact expected path, and remove
group/world write bits from any directory you own before using it. With the
matching host binary, set the variable explicitly in the host process
environment only, to the absolute canonical executable path:

```sh
export NXA_CONTAINER_BACKEND="$versioned/nxa-container-backend"
nxa server --tools real --tools-root "$workspace" --execution container \
  --gateway-image "$gateway" --container-image "$workload" --network disabled
```

Do not set `NXA_CONTAINER_BACKEND` inside a container or workload, in a
workspace file, or as a model/tool setting. The host does not search `PATH`,
download a backend, or treat it as an arbitrary plugin: the variable names
only the fixed first-party companion executable. Existing container startup
options and configuration, including image selection, allocation, project
grants, tool network policy, resource limits, and cleanup behavior, keep
their existing behavior and are supplied only through the host.

### Protocol and failure behavior

The host launches the companion on demand as a host-owned child process and
communicates over an inherited socket pair on stdin/stdout. Both sides negotiate protocol
revision 1 and the capability `container.lifecycle-v1`; the companion itself
is not a service, opens no listening public or Unix socket, and runs no
always-on daemon. The workload worker protocol remains version 2 with its
existing file budgets only, so existing gateway and workload images need no
change for this split. Negotiation checks the protocol revision and
capability, not the package version or architecture, so keep the manifest
version/platform matched to the host as described above.

There is no automatic fallback. A missing, non-canonical, group/world
writable, wrong-platform, stale, incompatible, crashed, or disconnected
backend makes container execution fail instead of running commands locally
or switching to another container implementation. An incompatible protocol
revision or missing capability is rejected at negotiation; install a matching
host/backend pair instead of expecting a downgrade path.

The private protocol uses newline-delimited JSON `[id, operation]` pairs
(maximum 2,162,688 bytes including LF). The first request is
`[1,{"hello":{"version":1,"capability":"container.lifecycle-v1"}}]`.
Both peers require an exact match. Later requests have strictly increasing
IDs, with up to 16 outstanding. The host owns the tool descriptors, image
selection, catalog grants, run leases, approvals and Build/Plan selection.
`resolve` inspects a local image. `open` binds the canonical root, project
mounts, mode, image pair, network and file budgets to a slot identified by
the opening request ID. The gateway limits live environments to two.
`call` carries only a slot, fixed operation name, normalized arguments,
output budget and remaining milliseconds. It returns status, effects,
evidence, bounded content, truncation and backend availability. No provider
settings or conversation history are included.

`[0,{"cancel":{"target":N}}]` interrupts a pending request without a separate
receipt. The original reply is authoritative. Missing or malformed replies
after dispatch mean uncertain effects; never replay the call. `close` waits
for confirmed cleanup. Host EOF cancels pending calls and releases workloads.
A crash can leave Docker resources behind; use the recovery procedure below.
The revision is private and experimental. Incompatible changes require a
new negotiated revision; there is no legacy companion transport.

### Offline acceptance

With the extracted binary in `NXA_CONTAINER_BACKEND`, an isolated writable
state directory and cached image IDs in `NXA_TEST_GATEWAY_IMAGE` and
`NXA_TEST_WORKLOAD_IMAGE`, run from the repository root:

```sh
python3 -B extensions/apps/container/check-backend.py "$NXA_CONTAINER_BACKEND"
python3 -B crates/nxa-tui/tests/core_workflow.py "$host" --multicall --container
cargo test -p nxa-container --locked --offline --features companion-client \
  --lib -- --ignored --test-threads=1 docker_managed_sessions_reuse_and_release \
  container_mode_switch_recreates_environment_and_revokes_old_scopes
```

Set `host` to the companion-enabled multicall. The Rust tests additionally
require `NXA_TEST_CONTAINER_WORKSPACE` to name a fresh canonical disposable
directory outside protected trees (on macOS use `/private/tmp`, not
`/private/var`). Run the same workflow and Rust tests without the companion
feature and variable for the integrated control. The standalone check covers
older/newer protocol rejection, EOF during execution, ownership cleanup and
restart with the original file effect visible exactly once.

### Upgrade, cold rollback, and removal

Keep each installed version in its own versioned directory; installing a new
version alongside the old one is the compatible upgrade path when the new
pair still negotiates revision 1 and `container.lifecycle-v1`. Before
replacing, switching, or removing a backend, gracefully drain active work:
stop dispatching new container tasks, finish or cancel existing tasks through
the host, let the host close and clean up workloads, and stop the host
processes. Do not swap the executable while a host process or container task
still uses it.

Ownership records and locks live in
`${XDG_STATE_HOME:-$HOME/.local/state}/nxa/container`. Keep the same
`XDG_STATE_HOME` across upgrade and rollback so the active host/backend pair
can reconcile outstanding ownership before and after the change. Cleanup,
adoption, and reconciliation must preserve existing records and user data
until ownership is confirmed resolved. If shutdown or cleanup is uncertain,
keep the records and follow [Recovering after an interrupted
session](#recovering-after-an-interrupted-session) before changing binaries.

After draining and stopping the host, switch `NXA_CONTAINER_BACKEND` for the
next host process to the new versioned canonical path; keep the old version
until the upgrade has been verified. For a cold rollback, drain and stop the
new host first, confirm ownership records are reconciled, set the variable
back to the retained old canonical path, and start the matching old
host/backend pair. Do not run old and new pairs against the same state
concurrently, and do not delete unresolved ownership records or user data as
part of rollback.

Before removal, drain and stop the host, confirm no workload or unresolved
ownership record belongs to the version being removed, and delete only that
versioned directory after it is no longer referenced. Preserve the state
directory, session stores, and other user data unless the operator
deliberately retires them after verified cleanup; follow the recovery
procedure first if ownership is uncertain.

## Recovering after an interrupted session

NXA leaves its ownership records in `${XDG_STATE_HOME:-$HOME/.local/state}/nxa/container`
when it cannot confirm cleanup. This can block subsequent container sessions.
Recovery is manual; restarting NXA does not resume a workload or undo writes
already made to the workspace.

1. Stop NXA processes using this state directory and keep them stopped during
   recovery. `owner.lock` contains the original PID for reference; the PID
   alone does not establish that the lock is stale. Confirm the original
   Docker daemon is reachable via the same local `default` context and Docker
   config. If Docker disconnected during a create, establish that no pending
   create can still complete before treating a missing container as gone.
2. For each `<nonce>.json`, inspect containers by the recorded full IDs, or
   list by ownership label if an ID was never recorded. Compare the full ID
   when present, the exact generated name, and the ownership label. Expected
   pairs are `nxa-gw-<nonce>` with `io.nxa.gateway-owner=nxa-gw-<nonce>` and
   `nxa-workload-<nonce>` with `io.nxa.workload-owner=workload-<nonce>`.
   Stop reconciliation if the daemon identity, record, or container identity
   is ambiguous. A failed inspect alone does not establish absence.
3. Remove the verified workload by full ID first, then the verified gateway.
   Confirm both are absent with successful daemon queries. Leave the ownership
   record and resolver file in place if cleanup fails or remains uncertain.
4. Once all recorded environments are verified gone, archive the matching
   ownership records and the stale `owner.lock` outside the state directory.
   Remove a leftover resolver file only after verifying it is the private
   temporary file generated for that session. Then restart NXA.

## Validation status

**Native Linux validation is outstanding.** Container execution can be selected
explicitly before the validation checklist passes, but do not treat the gateway
as an approved isolation boundary or claim Linux host/LAN isolation. Use only a
disposable workspace with no secrets or valuable data.
When a supported native Linux Docker Engine is available, run the accumulated
checklist as one validation pass and record engine/kernel versions, host/LAN
CIDRs, commands, and results here.

The current development host is macOS with Docker Desktop (`desktop-linux`,
LinuxKit 6.12.76, arm64), not a native Linux Docker host. Docker Desktop's
resolver was observed returning `198.18.7.38` for `registry.npmjs.org`; a plain
bridge container could reach the registry through that synthetic route, while
the original gateway policy rejected the reserved range. The opt-in probes now
exercise this narrow exception. Passing them on Docker Desktop still does not
validate the Linux host's own LAN interfaces or routes; native Linux validation
remains outstanding.

### Deferred native-Linux validation checklist

Run these checks together on the supported native Linux Docker Engine; do not
count Docker Desktop or a missing daemon as a pass:

- [ ] Record Docker Engine, kernel, architecture, selected context/socket, and
  actual host/LAN interface and route CIDRs.
- [ ] Run the default gateway checks for startup/readiness, workload capability
  drops, resolver mount, DNS behavior, bridge listener denial, and forwarding
  policy.
- [ ] With controlled public fixtures, verify successful public HTTPS egress
  and record the exact DNS answers and egress route.
- [ ] Verify denial of every host/LAN CIDR (including publicly numbered LANs),
  host gateway/interface addresses, sibling networks, and controlled metadata
  destinations; verify the expected deny counters.
- [ ] Verify IPv6 is denied and test IPv4-mapped IPv6 and relevant transition
  paths.
- [ ] Exercise DNS behavior, including attempts to use Docker embedded DNS,
  controlled rebinding answers, and access to blocked destinations by resolved
  address; record what the gateway does and does not prevent.
- [ ] Repeat the opt-in native host-gateway probe and public-egress probe; retain
  command output and distinguish direct egress failures from environment proxy
  requirements.
