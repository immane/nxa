# Task 26L.6 — Linux VM cross-platform verification

**Status:** Linux runtime verification completed on an isolated KVM Linux VM
against payload `7e94c18f…` from source `dd1364d1…` (2027-01-02); the final
clean `64a35c3f` archive contains the identical payload hash and is recorded
in [26l-candidate.md](26l-candidate.md#final-artifacts). The Unrestricted-mode
checks ran with **no sandbox helpers installed**; the sandboxed
Development/Strict and release workflows ran after installing `bubblewrap`
0.11.1. No product source changes were needed for Linux.

## Environment and artifact

- Operator-supplied VM: Ubuntu 26.04.1 LTS, kernel `7.0.0-56-generic`, x86_64,
  KVM, 1 CPU, 451 MiB RAM, 16 GB free disk, Python 3.14.4; initially no
  `bwrap`, Node, Docker or Rust. `rustup` installation was OOM-killed under
  451 MiB RAM, so the Linux release archive was cross-built in a local
  `linux/amd64` Docker container (manifest records `rustc 1.101.0`, `cargo
  1.101.0`) and runtime acceptance was executed on the VM. An ordinary test
  user `nxa` was used for sandbox/release tests; root was used only for VM
  setup/package installation.
- Source tree synced to `/root/nxa` (source-only; no build artifacts). The
  release manifest records clean source `dd1364d1` (`source_dirty: false`,
  tracked diff empty, untracked files false).
- Archive: `nxa-0.7.0-beta.0-x86_64-unknown-linux-gnu.tar.gz`,
  **2,593,978 B**, SHA-256
  `39f02e00fcdf08d05327d1849cd665ff751d3fe4673283a45598a4eab3bc054a`.
- Installed payload (`libexec/nxa/nxa`): **5,751,808 B**, SHA-256
  `7e94c18fa779f9e62b6871f3c7f580fa0c53d4f95d2378ebbd261c62469bc72b`
  (archive manifest pins all file sizes/hashes). Installed to a path with
  spaces: `/home/nxa/install with spaces/bin/nxa` via archive `install.py`.
- Manifest features: `tui,web,app,session-tasks-internal`, profile
  `release-linux-package`, default features disabled, Container omitted.
- Logs: local `dist/26l-linux/` (`docker-build.log`, `remote-basics.log`,
  `remote-unrestricted.log`, `remote-sandbox-suite*.log`,
  `remote-bwrap-install.log`; ignored by Git).

## Linux release and CLI smoke (no bwrap required)

Run as root before any sandbox helper was installed:

- `scripts/check-release-cli.py <installed nxa>`: **PASS** — packaged CLI,
  Server config, live one-shot, stdio Headless and TUI dispatch, no simulation
  markers.
- `scripts/check-unix-sessions.py <installed nxa>`: **PASS** — listing,
  preview, deletion, stale version, layout refusal and Linux XDG history store.
- Reference Host `unrestricted-env` scenario on Linux: **PASS** (native child
  excludes `TEST_OPERATOR`, inherits `TEST_INHERITED`).
- `scripts/test-release.py`: **37 tests PASS** (run against source checkout).

## Linux Unrestricted VM acceptance (no sandbox helpers)

Confirmed `bwrap` absent before this run. New
[`scripts/check-linux-unrestricted.py`](../../../scripts/check-linux-unrestricted.py)
uses disposable fixtures and a loopback provider to verify:

- explicit `--permission-mode unrestricted` session reports
  `{"backend":"local","permission_mode":"unrestricted"}`;
- `host_write`/`host_read` reach a file **outside** the project workspace;
- native `/usr/bin/env` inherits benign `NXA_UNRESTRICTED_INHERITED` while
  **not** containing the configured `TEST_OPERATOR` bearer variable (C3);
- native command reaches a loopback TCP server **without approval**
  (`approval-required` events absent; all 4 tool calls Succeeded);
- cancelling a run during `host_exec` kills the native process group and
  leaves no process with the unique cancellation marker;
- provider requests contain no operator bearer evidence.

Result: **Linux Unrestricted VM acceptance PASS** (also re-run after bwrap
install: PASS). Residual: Unrestricted intentionally permits same-user OS
access beyond child environment filtering (see [26l-cycle1.md](26l-cycle1.md)).

## Sandboxed Linux release workflows (after bubblewrap 0.11.1)

`apt-get install bubblewrap` (0.11.1-1ubuntu0.3); userns probe
`bwrap --unshare-user --ro-bind / / /bin/true` passed as root and user `nxa`.
Using the installed path-with-spaces binary as user `nxa`:

| Check | Result |
| --- | --- |
| `python3 -B scripts/check-release-cli.py <installed nxa>` | PASS |
| `python3 -B scripts/check-unix-sessions.py <installed nxa>` | PASS |
| `core_workflow.py <installed nxa> --multicall` | Server + Headless core coding workflow PASS |
| `linux_release_tasks.py <installed nxa>` | PASS — task negotiation, background command, output, fd-marker close cleanup |
| `stage3_parity.py <installed nxa> --multicall` | PASS — TUI onboarding, draft, approval, restore, model freeze, plan denial |
| `input_pressure.py <installed nxa> --multicall` | PASS (cancellation/burst metrics printed) |
| `extensions/reference-host/host.py <payload> --digest 7e94c18f… --failures --transfer` | **all 26 scenarios PASS** |
| `scripts/check-peer.py <installed nxa>` | PASS |
| `scripts/check-peer-history.py <payload> 7e94c18f…` | **16 cases PASS** |
| `scripts/check-linux-unrestricted.py <installed nxa>` | PASS |

### Test-harness portability fixes discovered on Linux

These were test-harness issues, not product defects:

1. `extensions/reference-host/host.py` Server launch environment now includes
   `PATH`; without it Linux `find_backend` could not locate `bwrap` (macOS uses
   absolute `/usr/bin/sandbox-exec`). This fixed `plugin-v2` and other
   Development/Strict scenarios on Linux.
2. `host.py` transfer reaping now uses the same `/proc` fd-marker check as
   `linux_release_tasks.py` on Linux, because `--unshare-all`/`--new-session`
   places the command PID in a bwrap PID namespace; the fixture writes
   `exec 9>owned` and the host verifies no process retains fd 9 after stop.
   macOS keeps the existing positive-PID probe. `run_transfer` passes on
   Linux.
3. New `scripts/check-linux-unrestricted.py` provides repeatable disposable
   Unrestricted VM coverage.

The modified `host.py`, `transfer.json` and new `check-linux-unrestricted.py`
are committed in `64a35c3f`; the exact file hashes run on the VM match that
commit (`host.py` `c356bed3…`, `transfer.json` `76b420ca…`). Runtime Linux
re-tests above used that source checkout harness against the installed payload
(`7e94c18f…`, identical in the `dd1364d1` and `64a35c3f` archives).

## Coverage boundary and remaining work

- Linux build was performed in a `linux/amd64` container, not on the 451 MiB
  VM; Linux **runtime** acceptance ran on the real VM.
- Web browser GUI and container backend were not exercised on Linux; Web Node
  tests ran on macOS. Linux peer/protocol and TUI/CLI/Server/Headless/Unrestricted
  checks done here passed.
- Linux final archive and pinned-digest verification are recorded in
  [26l-candidate.md](26l-candidate.md#final-artifacts) (archive
  `a756d1b0…`, 2,593,984 B, clean source `64a35c3f`, payload `7e94c18f…`).
- Windows native verification is in [26l-windows.md](26l-windows.md); the final
  macOS candidate, mounted minimal image, disabled release variant surfaces,
  26M signing/freeze remain in [26l-candidate.md](26l-candidate.md) and 26M.

## Development sandbox environment isolation

`python3 -B scripts/check-development-env.py <payload>` passed on Linux as
ordinary user `nxa` (and on macOS with the Full candidate): under explicit
Development mode, the `host_exec /usr/bin/env` tool finished `Succeeded` and
returned real `PATH=…` output while `TEST_OPERATOR` and
`NXA_DEVELOPMENT_MARKER` were absent. The script verifies marker absence plus
positive real env output, not the complete environment variable set. (The
initial probe passed on Linux; the hardened `PATH`/tool-success assertion was
rerun on macOS PASS and its Linux post-review rerun was blocked by the VM SSH
connection closing; see `26l-candidate.md` review note.)
