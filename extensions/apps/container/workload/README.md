# Workload image prototype

`Dockerfile` builds the two fixed container executables: `container-worker` for
the bounded file protocol and `nxa-keeper` as the idle container entrypoint.
The current host requires worker protocol version 2 with mandatory tool budgets.
Rebuild workload and benchmark adapter images from the current sources; see
[protocol compatibility](../README.md#worker-protocol-compatibility).
The Dockerfile defaults pin the image indexes for
`rust:1.99.0-alpine3.23` (`sha256:42c2519fdf75d9e34cc61a1aaf34b1a684da9bfd65fe5daefef98d92a801b001`)
and `alpine:3.23` (`sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2`).
Choose `linux/arm64` or `linux/amd64`; other architectures are rejected.
The recipe selects the builder's installed Rust `1.99.0` toolchain, overriding
the workspace's floating `stable` channel. The Rust builder and runtime both
use musl/Alpine; the runtime installs `bash=5.3.3-r1` and
`ca-certificates=20261020-r0` from the Alpine 3.23 repository. Base manifests
and package versions are pinned, but package availability still depends on
the repository retaining those versions.
Build arguments can override the defaults and must remain digest-pinned and
reviewed. The root `.dockerignore` excludes build outputs and common local
secret files from the build context.

The image runs its healthcheck through `/bin/bash -c`, the same shell used by
`host_exec.shell_command`. The keeper healthcheck verifies that `nxa-keeper run` is
still a direct child of the container init process (the workload uses Docker's
init shim to forward stop signals and reap the keeper). The workload lifecycle also
checks the exact container ID, ownership label, running state, and Docker health
status before constructing its file/exec adapters. This is a process-liveness
gate only; it does not validate network isolation, worker correctness, or
security of an image that has not been reviewed and pinned.
After Docker reports the workload healthy, NXA also runs a bounded `/bin/bash`
probe before admitting tools. Older or custom workload images without Bash fail
at this stage even if their own healthcheck passes.
Before registering tools, NXA also checks resolver/workspace access and runs a
read-only v2 worker request. On Linux the workload runs with NXA's effective
non-root numeric UID/GID; Docker Desktop on macOS retains `1000:1000`. Linux
engines that remap users or lack matching workspace access can fail this
admission check. The startup path does not change host ownership or mode bits.

The lifecycle explicitly passes `--entrypoint /usr/local/bin/nxa-keeper`
and the `run` argument; overriding the image entrypoint without that argument
makes the keeper exit with status 2. Both local `sha256:<image-id>` references
and `repository@sha256:<digest>` references use the gateway's immutable-image
validation. Mutable tags are not accepted.

The container worker uses a container-specific replacement-metadata policy for
workspace writes and patches. If the mounted filesystem explicitly reports
Linux xattrs or inode flags as unsupported (as Docker Desktop's `fakeowner`
mount does), replacement proceeds atomically while preserving mode bits and
all metadata the filesystem exposes. Unsupported xattrs/flags cannot be copied
through that filesystem; local host file tools retain the stricter fail-closed
policy. This is a compatibility limitation, not a claim that host metadata is
fully preserved by every Docker sharing backend.

If server session creation returns `503 container environment is unavailable`,
check the host server's stderr for `container environment preparation failed`.
Workload failures name the preparation stage (configuration, creation,
readiness, or transport) without forwarding Docker output or credentials to
the client.

The session composes workload and gateway ownership internally and mounts a
private host-generated resolver file containing only `nameserver 127.0.0.1`.
The resolver file is retained if cleanup becomes uncertain so a possibly-live
workload is not left with its DNS backing removed. A local Docker Desktop arm64
lifecycle smoke check passed with the resolver mount; other host sharing
configurations and network isolation remain unvalidated.

The internal owner reserves one of two slots before gateway creation and
keeps the slot occupied if cleanup is uncertain. A durable,
owner-only metadata record is written under `XDG_STATE_HOME/nxa/container`
(fallback: `~/.local/state/nxa/container`) before workload creation. It
contains only generated names/IDs and trusted Docker/resolver paths. A process
lock prevents another nxa process from taking ownership; a stale lock or
leftover record fails closed. See [manual crash recovery](../README.md#recovering-after-an-interrupted-session).

These are development prototype inputs, not approved release image inputs. Do
not publish this prototype as a supported image until its architecture,
licenses, toolchain, dependency provenance, and runtime contents are reviewed.
The lifecycle is available only through opt-in container-enabled TUI/server
builds and explicit execution-mode flags. Native Linux network/isolation
validation remains outstanding; successful startup is not security approval.
