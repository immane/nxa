# Container execution prototypes and gateway checks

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

Once a project is open, the desktop launcher stops forcing local execution and
passes the project root to the server, which resolves the configured execution
mode. Before any project is selected, the service still runs locally with fake
tools so the in-app folder picker works. If the configured container cannot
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
python3 -m unittest -v containers/test_policy.py
containers/check-docker.sh
```

The separate workload image is a development prototype and is built from the
repository root (choose `linux/arm64` or `linux/amd64` for the local engine):

```sh
docker buildx build --platform linux/arm64 --load \
  -f containers/workload/Dockerfile \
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
CHECK_LINUX_HOST_ISOLATION=1 containers/check-docker.sh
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
