# nxa — Quickstart

## Install the terminal

macOS Apple Silicon or x86_64 Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

Windows x64 (PowerShell):

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

The installers download prebuilt terminal assets from GitHub Releases
(`latest/download` first; if absent, a matching published package including
betas), verify SHA-256 and run `--version`. Rerun to upgrade. Availability
starts with the first release containing the new terminal assets. On Unix
add `export PATH="$HOME/.local/bin:$PATH"` to your shell profile if needed,
or run `~/.local/bin/nxa` immediately. Windows installs under
`%LOCALAPPDATA%\Programs\nxa\bin` and updates your user PATH.

Run `nxa` in a project. With a configured model, the TUI opens the real
workspace directly. With no model, it opens **Connect a provider** and never
starts a simulated conversation. Choose **Free (Auto)** for keyless online
access, or pick a service and press Enter, then paste a key and press Enter. A
detected environment variable can be used by pressing Enter without pasting;
only its name is saved. Local Ollama needs no key. Connecting requests the model
directory, not a chat completion. A recommended available model is selected
automatically; otherwise choose one with the arrow keys. If discovery fails,
retry or press Tab to enter an unverified model ID. Esc skips setup; submitting
an unconfigured draft reopens it and keeps the text for explicit submission.
Use `:connect` or send exactly `/connect` to add a service later. `:model`
switches configured models. Custom endpoints remain in Web settings or the
optional Unix `nxa config` wizard (Python 3).

## Status snapshot

- See `git status` and `git log` for the current worktree and revision.
- Implementation stage: **0.7.0-beta.0**, built on the M0 runtime:
  Chat Completions, OpenAI Responses, and Anthropic Messages adapters
  (`nxa-openai`, HTTP or
  HTTPS through verified TLS) and development-mode file
  tools (`host_read`/`host_list`/`host_search`/`host_write`/`host_patch`) plus
  sandboxed `argv` execution (`host_exec`: no implicit shell, configurable network,
  `sandbox-exec` on macOS, `bwrap` on Linux) via `nxa-tools`, with shared
  project/temp/protected-path rules in `nxa-permissions`. Operations inside
  the project root and temp directories are automatic; other paths need
  approval, and `--strict-tools` restores project-jailed reads with per-call
  confirmation. Web and desktop also import authenticated local command-tool manifests
  (Settings → Plugins); each call keeps exact-call approval and runs through the
  same sandbox. No MCP or browser-code plugins.
  **Scoped M0 acceptance is complete (2026-11-02)**; see
  `docs/tasks/04-m0-gates.md` for first-execution separation, cold-cache deferral,
  and measurement limitations. This does not certify real-provider security or
  subsequent milestones.
- The [migration record](docs/tasks/08-architecture-migration.md) documents
  implemented M4 consolidation slices and passing default-feature macOS
  workspace tests. Linux filesystem/metadata and sandbox-isolation validation
  remain blocked; escaped-descendant cleanup is still limited. Continued
  macOS-only development is not cross-platform security acceptance.
- Responses and Messages are covered by offline fixtures, not universal live
  compatibility evidence. The TUI, server, and the explicit `nxa run` one-shot
  use live providers. See [Testing](docs/testing.md) for routine checks and the optional
  suite. CI's Ubuntu/macOS jobs do not replace the outstanding platform-specific
  security evidence.

## Prerequisites

- Rust stable (`rust-toolchain.toml` selects the floating `stable` channel,
  not an exact version; includes `rustfmt` + `clippy`)
- `cargo-nextest` for the normal test workflow; `cargo test` is a fallback
- Python 3 (stdlib only) for `tools/perf`
- System `openssl` on `PATH` for HTTPS providers on Linux; OS sandbox support for
  `host_exec` (`sandbox-exec` on macOS, `bwrap` on Linux; no unsandboxed fallback)
- Xcode Command Line Tools on macOS if you want coverage (`llvm-cov`/`llvm-profdata`)
- `--locked --offline` checks need the toolchain and locked dependencies
  already installed/cached. Initial setup may need network access. Cargo's
  `--offline` does **not** prevent runtime model API requests or billing.

## Start from source

```sh
cargo run -p nxa-cli --locked --offline -- run 'Reply with exactly Hello, world!'
# Interactive terminal; configure a provider/model below before submitting:
cargo run -p nxa-tui --locked --offline
```

The `nxa-cli` line is the live one-shot: it uses the configured startup model
and may incur provider charges.

### Build integrated platform packages

| Target | Build on the target platform | Contents |
| --- | --- | --- |
| macOS arm64 | `sh scripts/package-macos-dmg.sh` | One DMG: native App, embedded Web, TUI, Server, live one-shot and both Headless modes |
| Linux x86_64 | `python3 scripts/package-release.py --offline` | One `.tar.gz`: minified embedded Web through Server, TUI, live one-shot and both Headless modes; no desktop App |
| Windows 11 x64 | `python -B packaging/windows/build.py --fetch-build-sdk --output-dir dist` | One portable ZIP: `nxa.exe` desktop App and the shared `nxa-cli.exe` console/backend ([prerequisites](packaging/windows/README.md)) |

On Windows, `nxa.exe` opens `%USERPROFILE%\nxa-workspace` on first launch.
Use **Open Project…** in the tray to change the remembered startup folder.
The console still uses the working directory you launch it from.

For a CI build without publication, run **Release** on the desired source ref
and leave `tag` blank. Download the three platform artifacts and their SHA-256
sidecars. Run the platform acceptance checks before tagging a release. Published
GitHub Releases list checksums in the notes and attach sidecars for the
fixed-name terminal downloads (`nxa-darwin-arm64.tgz`, `nxa-linux-x64.tgz`
and `nxa-windows-x64.exe`). Tags of the form `vX.Y.Z` publish as latest;
other version tags remain prereleases.

The macOS build needs Python 3, the native SDK, and `xz` with ARM64 BCJ support.
It verifies the finished DMG with `hdiutil` and requires it to be strictly
smaller than 1,474,560 bytes. After copying the App to `/Applications`, run
`/Applications/nxa.app/Contents/Resources/nxa tui`, or link that executable
from a directory on `PATH` (after moving any old standalone `nxa` entry).
No second backend executable is needed.

### Build and install the Unix CLI archive

Packaging requires Python 3.11+, the normal Rust build prerequisites and, on
Linux, esbuild 0.28.2 for default Web asset minification. Install `esbuild`
on `PATH` or set `NXA_ESBUILD` to its absolute path; the installed archive
does not require esbuild. It builds the current host target on Linux or macOS
(no cross compilation), with container support in the shared backend, in a
separate `target/release-package` directory:

```sh
python3 scripts/package-release.py --offline
python3 scripts/test-release.py
```

Omit `--offline` only when dependency downloads are intended. The output is
`dist/nxa-<version>-<rust-host-target>.tar.gz` plus `.tar.gz.sha256`.
Existing output files are never overwritten; use `--output-dir PATH` for a new
build. Packaging rejects mismatched Python/Rust architectures (including mixed
Rosetta/native tooling) before building; platform labels come from the Rust
target. The archive contains `bin/nxa`, one private multicall executable and
its paired configuration wizard in `libexec/nxa/`,
`LICENSE`, `install.py`, and `manifest.json` with per-file checksums and build
provenance.
The manifest records commit, dirty state, tracked-diff hash, a content hash of
existing tracked files plus the release scripts, lockfile hash, compiler and
features. A dirty or untracked tree is explicitly marked and is
not a claim of an exact reproducible source snapshot. No publication, signing,
notarization, container images, or automatic downloads are performed.

After obtaining an archive from a trusted source, change into the directory
containing both the archive and its sidecar, then verify its checksum (macOS:
`shasum -a 256 -c FILE.tar.gz.sha256`; Linux: `sha256sum -c FILE.tar.gz.sha256`),
then extract and install without Cargo or root:

```sh
tar -xzf nxa-<version>-<rust-host-target>.tar.gz
cd nxa-<version>-<rust-host-target>
python3 install.py "$HOME/.local/bin"
```

The installer checks host OS/architecture and all three installed files before
copying; it refuses symlink command destinations. It replaces existing regular
command files, but does not change configuration or history. Private binaries
from older installs are no longer used and are left untouched by upgrades;
`scripts/uninstall.sh` can remove an old installation before installing the
new one. Installation is
not transactional: a filesystem error during copying can leave a partial
installation. Python 3 is also needed by `nxa config`. Native runtime
dependencies (OS sandbox support, plus system OpenSSL and compatible glibc
on Linux) still apply. Checksums detect corruption, not authenticity. These local
artifacts are not signed or security-certified releases; container support
remains experimental and local execution remains the default. Extracted-install
smoke checks have been run on macOS arm64 and Linux x86_64 reference hosts;
other architectures and older OS/glibc versions have not been validated.

With the installation directory on `PATH`, [map your TUI workspace](#tui-shared-and-local-saved-sessions)
on Linux or macOS, then use:

```sh
nxa --help
nxa config
nxa tui
nxa server --port 8471
nxa run "hello"  # Uses the configured startup model
```

### Run one prompt from the command line

Current multicall releases include `nxa run`; the legacy standalone installer
does not.

```sh
nxa run 'Reply with exactly Hello, world!'
```

`run` uses the configured startup model (most recent, first favourite, then
first configured). It sends one task to the configured provider and may incur
provider charges. It does not open a TUI, register tools, read project content,
or save a session. On success stdout contains only the completed reply, with
a final newline. Errors go to stderr and exit nonzero; missing or invalid
arguments give exit code `2`. Use `nxa run -- "-prompt"` if the prompt starts
with `-`.

In an interactive terminal, `nxa` alone opens the TUI. Otherwise it prints help.
Only `nxa` is installed in the command directory. Its private programs are
installed in `libexec/nxa/` beside that directory (by default,
`~/.local/libexec/nxa/`). Keep both directories together and add only the command
directory to `PATH`. Use a separate installation prefix for each copy of nxa.
Archives built from this checkout and source installs use the paired
`nxa-headless` child for terminal sessions. The TUI does not start an HTTP
server or fall back to an in-process backend if that child is unavailable.

For the experimental Apple Silicon menu-bar app and drag-to-Applications DMG,
run `scripts/package-macos-dmg.sh` on an arm64 Mac with matching Xcode/Swift and
Rust toolchains, Python 3, xz with ARM64 BCJ and esbuild 0.28.2. Put `esbuild`
on `PATH` or set `NXA_ESBUILD` to its absolute path. The packager minifies
the embedded JavaScript and CSS at build time; the installed app does not
require esbuild. It builds the bundled server with the `release-package` Cargo
profile, which strips symbol tables and favors size; use the ordinary release
profile when you need symbols for local diagnosis. The app starts the loopback
server and opens the workspace
in a built-in macOS WebKit window; no browser or Web App installation is needed.

For a local five-surface candidate, run
`scripts/package-macos-dmg.sh --five-surface OUT`. The candidate keeps one
multicall executable at `nxa.app/Contents/Resources/nxa`, rather than bundling
a separate Server. From a copied candidate App, invoke that path with `tui`,
`server`, `headless`, or `config` (`config` requires Python 3). An optional
shell symlink can point to this executable without copying it; do not replace
an existing `nxa` installation. This candidate is for local validation, not a
replacement for the current release DMG.

**Open in Default Browser** is available in the menu bar when you want a
browser tab instead. Both paths sign in with a one-use login code. The launcher
keeps the server token in memory without using the macOS Keychain. Restarting
the service keeps the same token; quitting and relaunching generates a new
one. If an older browser tab loses access, use **Open in Default Browser**
again. **Open nxa** focuses the built-in window.
The integrated macOS App package enables `container` and
`session-tasks-internal` by default; see [local App build and update
rules](docs/testing.md#local-macos-app-build-and-update-rules) before rebuilding
it locally.

If the project is on an external volume, macOS may ask for file access again
after a new build; allow it in **System Settings → Privacy & Security →
Files and Folders**. Saved conversations are shared, but browser-local
appearance and background settings are separate. **About nxa** shows
the installed app version. The
menu can also restart the server, show logs, or quit (which stops the server).
Restart can stop a stale `nxa-server` owned by the
current user and listening on `127.0.0.1:8471`; other listeners are left alone.
Without a saved startup folder, the macOS App creates or reuses
`~/nxa-workspace` and starts real tools scoped to that folder. Choose
**Open Project…** in the menu bar or in Web Settings → Projects to switch.
Confirming a folder restarts the service and interrupts active tasks. The
App remembers the folder once the service is ready. If the saved folder is
missing, choose another project or **Use Default Workspace**. Add or switch
additional project folders in the Web client without restarting.

New session project assignments are stored in `session-projects.json` beside
the local session store. To recover older assignments, open the original
browser at the same loopback address and port, then choose **Settings →
Projects → Preview saved session project import**. Verify the assignments
before importing, then quit and reopen the desktop app. The import only adds
matched assignments and does not copy chat history or credentials.
On macOS, the app and CLI use the system TLS trust store for HTTPS providers.
Homebrew OpenSSL is no longer required and `NXA_OPENSSL_EXECUTABLE` has no
effect on macOS. Certificate and hostname verification remain enabled.
App data and saved sessions live outside the app
bundle. This script currently produces an **unsigned, unnotarized** DMG for
local testing; it is not ready for direct public distribution.

### Experimental container mode

Release builds with Container support include the host implementation.
Only the experimental `container-companion` build requires a separately
installed [backend and explicit operator path](extensions/apps/container/README.md#local-container-backend-companion).
If that backend is unavailable, Container requests fail. Local mode works
without installing it.

An explicit prototype path is available with container-enabled builds, including
the TUI and server installed by `scripts/install.sh`. This
does **not** provide a validated isolation boundary: native Linux host/LAN,
metadata, IPv6/DNS, and public-egress checks remain outstanding. Do not use it
with secrets or valuable workspace data. The workspace is live-mounted and
container tool calls can modify it. See [`extensions/apps/container/README.md`](extensions/apps/container/README.md)
and the [container design](docs/design/11-container-execution.md) before opting
in. In the TUI, Tab selects the next task's mode. A task that changes between
Build and Plan recreates the environment before running, discards container-local
caches, and uses a read-only workspace in Plan. If the old environment cannot
be removed, the next task stops before contacting the model. Local mode remains
the default.

```sh
# Replace both references with the exact immutable repo@sha256:digest values
# for locally available, reviewed development images.
cargo run -p nxa-tui --features container --locked --offline -- \
  --execution container --tools-root "$PWD" \
  --gateway-image 'gateway@sha256:<64-hex-digest>' \
  --container-image 'worker@sha256:<64-hex-digest>'

# The server additionally requires --tools real and its normal auth token.
cargo run -p nxa-server --features container --locked --offline -- \
  --tools real --execution container --tools-root "$PWD" \
  --gateway-image 'gateway@sha256:<64-hex-digest>' \
  --container-image 'worker@sha256:<64-hex-digest>' \
  --auth-token-env NXA_SERVER_TOKEN
```

These are experimental startup options, not a supported secure deployment
recipe. Images must already be available locally; startup does not pull them.
In container mode, `host_exec` accepts exactly one of `argv` (direct execution,
no shell parsing) or `shell_command` (run as `/bin/bash -c` inside the workload).
For example, use `{"shell_command":"pytest -q tests | head -60"}` for a pipeline;
prefix the command with `set -o pipefail;` when the pipeline should fail if an
earlier stage fails. Shell commands keep the same workspace, container
authorization, deadline, cancellation and output limits as `argv`; they do not
add host access. Each call starts a new shell, so shell state is not carried
between calls. This does not change host development-mode `host_exec`, which
remains argv-only behind its mandatory OS sandbox.

## Everyday commands

```sh
cargo fmt --all --check
cargo nextest run -p nxa-runtime --locked --offline
cargo clippy -p nxa-runtime --all-targets --locked --offline -- -D warnings
# Fallback without nextest:
cargo test -p nxa-runtime --locked --offline
# Tools/TUI/server modules are registered in a shared behavior target:
cargo test -p nxa-tools --test behavior fs_patch --locked --offline
python3 -m unittest discover -s tools/perf -p 'test_*.py'
RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked --offline
```

Select affected packages and run Cargo commands sequentially against the shared
target directory. Routine checks use default features and skip ignored tests;
the full optional suite is documented in [Testing](docs/testing.md).

## Layout

| Path | What |
|---|---|
| `crates/nxa-core` | Domain types, errors, limits, ports. Dependency-free |
| `crates/nxa-validation` | Closed M0 JSON/schema validator for tool arguments |
| `crates/nxa-config` | Revision-2 provider/protocol/model/mode config, favourites/recents, revision-1 migration, file persistence |
| `crates/nxa-context` | Pure context estimation/calibration, safe reduction planning, and untrusted memory projection; no provider/tool I/O |
| `crates/nxa-fakes` | Scripted deterministic provider/tool/store doubles (test-only) |
| `crates/nxa-tools` | Real file tools and sandboxed `host_exec`: `host_read`/`host_list`/`host_search`/`host_write`/`host_patch` plus mandatory-OS-sandbox `argv` execution; development adapters accept exact canonical runtime scopes |
| `crates/nxa-container` | Opt-in container gateway/workload lifecycle, Docker worker transport, container tool composition, and worker/keeper binaries; depends on `nxa-tools` for filesystem executors |
| `crates/nxa-permissions` | Shared canonical project/temp/protected-path rules for runtime policy and real adapters; session grants stay runtime-owned and non-persistent |
| `crates/nxa-openai` | Streaming Chat Completions, Responses, and Messages adapters over HTTP/HTTPS |
| `crates/nxa-runtime` | Single-active-run loop: policy, cancellation, quarantine, ordered events |
| `crates/nxa-server` | Loopback HTTP frontend: sessions, SSE streams, config-gated selection |
| `crates/nxa-tui` | Interactive terminal with Free and configured providers |
| `crates/nxa-headless` | Interactive stdio transport and live one-shot execution |
| `crates/nxa-integration` | Cross-crate behavior and regression tests |
| `tools/perf` | stdlib-only startup/readiness measurement harnesses + their tests |
| `docs/` | Design, contracts, task gates; start at `docs/index.md` |

## Free (Auto)

In the integrated terminal, select **Free (Auto)** in `/connect` and confirm
the data notice. Web and desktop offer Free when there is no selectable
model and ask before the first send. A standalone Web server still requires
local `--auth-token-env` authentication for live inference. This local
credential is never sent to a model service.

Free checks the public model directories of [Kilo](https://kilo.ai/docs/gateway/models-and-providers)
and [Vireonix](https://vireonix.ai/docs).
It uses only built-in anonymous routes, without provider keys, registration
or changes to your provider list. Kilo `kilo-auto/free` and Vireonix `auto`
route requests internally; the underlying model may vary. Kilo free models
are rate limited per IP address and may route to providers that log prompts
or use them to improve their services. **Chat history, code and tool results
can leave your machine. Free providers may log or use them for training.**
Use a trusted provider for private work.

Availability and quotas vary. After rate limits or an unavailable model,
the terminal and persistent Web sessions can switch for the next message;
start a new chat for a nonpersistent Web session. Failed tasks are not
replayed automatically. If no eligible model is available, retry later or
connect a provider. Services requiring keys, even with free quotas, belong
in your own provider configuration.

## Interactive runs

In the TUI composer, **Enter** starts a task when idle or steers the current
run at its next safe model boundary. **Cmd+Enter** on macOS or **Ctrl+Enter**
queues a separate task. **Shift+Enter** inserts a newline. Bracketed paste
inserts the entire multiline draft without submitting it. Terminals that
send the same code for modified and plain Enter cannot distinguish them;
Ctrl+J and Alt+Enter also insert a newline.

Use `:queue` to inspect waiting prompts, `:queue clear` to remove them, or
`:queue resume` after reviewing a pause. Prompts stay in the live terminal
session, retain their input mode and Skill selection, and use the model
selected when they start. Only the active slot advances its queue, after
successful completion and snapshot reconciliation. A steer that was not
confirmed remains available for recall; it never starts a second task.

The TUI warns when the finalized runtime snapshot reports potentially
incomplete content, or when completeness cannot be confirmed. If the event stream closes before a run
reaches its terminal outcome, the TUI reports an error rather than claiming a
complete transcript. An incomplete or unconfirmed run is also summarized on
stderr after terminal restoration, even if its earlier notice was scrolled out
of view.

The TUI uses real development tools rooted at the working directory and private
local history. With a configured model, it opens the real workspace directly.
Without a model, the integrated terminal opens provider setup: choose Free
after reviewing the consent prompt, or use `:connect` to add a provider. It
does not start a simulated conversation, and startup never submits a prompt.
Provider credentials are resolved at submission.

## Use a configured model in the TUI

Configure a provider and model in the user configuration. Credentials can be
referenced by environment-variable name or stored separately by the config
helper. For environment references, export the variable **before starting the
TUI in the same shell**. No server is needed.

Configuration lookup uses `NXA_CONFIG` when nonempty, otherwise
`$XDG_CONFIG_HOME/nxa/config.json`, falling back to
`$HOME/.config/nxa/config.json` (also on macOS). The server additionally
accepts `--config PATH`, which takes precedence. The TUI intentionally has no
provider `--config` flag:

```sh
export NXA_CONFIG=/path/to/config.json
```

From the repository root, build and install `nxa` to `~/.local/bin` (or pass
another command directory). Installation requires Cargo, Python 3, and the
locked dependencies;
Cargo may use the network if they are not cached. The installed Headless
backend and Server include experimental container support; local execution
remains the default.

```sh
./scripts/install.sh
nxa config
nxa config provider
nxa config model
nxa
```

`./scripts/install.sh` also runs `scripts/setup.sh` after installation. That
runner executes every idempotent `.sh`/`.py` module in `scripts/setup.d/` in
lexical order, so newly added setup modules run automatically; run
`./scripts/setup.sh` again to reapply them.

Cargo package names remain unchanged; for example,
`cargo run -p nxa-tui` still builds and launches the development TUI with
its in-process backend.

Run `nxa config` for the interactive configuration menu. Provider presets
include DeepSeek, OpenCode Go, local Ollama, OpenAI, Anthropic, OpenRouter,
and custom endpoints.
Review the selected endpoint before supplying credentials. Deleting a provider
can also remove its associated models and their favourites/recent entries only
after confirmation; deletion of a stored key is a separate choice.
OpenCode Go requires an active subscription and an API key; nxa identifies
its requests and sends a session identifier to the official Go endpoint. Model
availability and account privacy settings remain subject to the service.

To remove the installed commands while retaining configuration and credentials,
run `./scripts/uninstall.sh` and confirm. Pass the same install directory if you
used a custom one: `./scripts/uninstall.sh /path/to/bin`.
If upgrading from a release that installed `nxa-tui`, `nxa-server`,
`nxa-headless`, and `nxa-config` directly into `bin`, remove those exact old
files manually after confirming they belong to that installation. Neither
installer nor the new uninstaller removes them automatically.

The helper uses the same `NXA_CONFIG`/XDG default path. It can save an API key
in a separate `$XDG_CONFIG_HOME/nxa/credentials.json` file (or
`$HOME/.config/nxa/credentials.json`), with file mode `0600`. Keys are
stored **in plaintext**, not encrypted; other processes running as the same
user, backups, and development tools with access to that path may read them.
Keep the credentials directory outside any workspace exposed to tools. The
helper can also retain an environment-variable reference instead. Python 3 is required at runtime;
the helper uses the installed `nxa-server` config validator before writing.
When editing a stored credential, leave the hidden API key prompt blank to keep
it, enter a new value to replace it, or enter `-` to delete it. A deleted key
must be replaced before that provider can authenticate. The credentials and
config files are saved separately; if the second save fails, the helper reports
that the credentials file was already updated.
Ensure the install directory is on `PATH`. Existing endpoint and token limits
can be cleared by entering `-`.
Avoid editing the same config concurrently; the helper detects changes made
while it is prompting, but cannot coordinate with other writers.
Provider and model entries can be selected by number or ID. When editing a
provider, the helper lists locally configured models and, if the endpoint and
credential environment variable are set, automatically requests the provider's
model list. This sends the credential to the configured endpoint, so use only a
trusted endpoint (HTTPS for remote services). Redirects are not followed;
unsupported or unavailable model-list APIs fall back to local/manual input.

Use the complete revision-2 example below. Revision 2 requires a provider
`protocol`: `chat_completions`, `openai_responses`, or `anthropic_messages`.
`adapter` (`direct` or `relay`) describes routing, not the protocol or an
implemented plugin system. Revision-1 files without `protocol` remain readable
as Chat Completions; saving writes revision 2. Missing config starts empty;
invalid config fails startup explicitly. Config saves do not create missing
parent directories, so create the chosen directory first.

### Layered operational settings

Runtime budgets are configured separately from the provider/model file, so TUI
usage saves cannot flatten operational overrides. Both TUI and server accept an
optional machine base (`/etc/nxa/base.jsonc`, or `NXA_BASE_CONFIG`),
`--base-config PATH` to select a different base, and repeatable
`--config-overlay PATH` flags. Layers merge built-in profile defaults → base →
overlays in command-line order. Use `--check-config` to validate or
`--print-effective-config` to inspect resolved values without starting the UI or
server. Operational input uses JSONC (JSON with `//` and `/* */` comments);
effective output is plain JSON. Comments are recognized only outside strings,
so string contents are preserved. Trailing commas and other JSON5 syntax are
not supported. The separate provider/model `config.json` remains strict JSON
and is unchanged.

Complete example: [`config/base.jsonc`](config/base.jsonc). It lists every
configurable runtime budget, provider deadline/retry default, tool budget,
server lifecycle setting, and TUI preference. Its values
match the existing TUI and ordinary server defaults. Choose it explicitly:

```sh
cargo run -p nxa-tui --locked --offline -- --base-config config/base.jsonc
```

For example, a partial overlay can contain:

```jsonc
{
  "revision": 1,
  "defaults": {
    "runtime": {
      "max_tool_output_bytes": 131072
    }
  },
  "profiles": {
    "tui": {
      "runtime": {
        // Override only the TUI turn budget.
        "max_model_turns_per_run": 96
      }
    }
  }
}
```

The TUI and server profiles list every configurable core budget: turn and tool-call
limits, run/tool/approval timeouts, retained context, argument assembly and
tool output byte limits, event channel capacities, and concurrent operations.
Only `tui` and `server` profiles belong in the shared `base.jsonc`.
[`config/benchmark.jsonc`](config/benchmark.jsonc) is an ordinary settings file
with the same schema, provided as an example for benchmark budgets. Use it with
`--benchmark-pilot --base-config config/benchmark.jsonc`; the benchmark profile
and ordinary TUI, server, and stdio runs also use these runtime limits by
default. Base files and overlays can override them. Snapshot summaries retain at most 512 tool
outcomes even though the run budget allows 4096 calls, and report truncation
when that bound is exceeded. This file does **not** select
container execution, real tools, images, or credentials. A benchmark pilot
requires a container-enabled build, explicit container/real-tool selection,
immutable gateway and workload image references, and an auth-token environment
variable. For example, after preparing the images and provider config:

```sh
cargo run -p nxa-server --features container --locked --offline -- \
  --benchmark-pilot \
  --base-config config/benchmark.jsonc \
  --config /path/to/provider-config.json \
  --execution container --tools real \
  --gateway-image 'GATEWAY@sha256:DIGEST' \
  --container-image 'WORKLOAD@sha256:DIGEST' \
  --auth-token-env NXA_BENCH_SMOKE_TOKEN
```

Set `NXA_BENCH_SMOKE_TOKEN` and the provider credential referenced by the
selected user config in the environment of the server process; never put secret
values in config files or command arguments. Replace the image placeholders
with valid immutable references. See the [benchmark run notes](docs/research/agent-benchmarks.md)
for image preparation and workspace requirements. There is no benchmark-specific
config option, environment variable, or reserved file name. Provider sections
include `connect_timeout_seconds` (10),
`context_discovery_timeout_seconds` (10), `fallback_call_timeout_seconds` (600,
also the hard per-call cap when the run deadline is farther out), and
`retry_backoff_seconds` ([1, 2, 5, 10, 30, 60]; retries stop after the final
delay). Frontend presentation
overrides belong in top-level `tui`, `defaults.tui`, or `profiles.tui.tui`; nested partial
overrides inherit previous values. Unknown fields, invalid types, duplicate
keys, and invalid inactive profiles fail validation. Each file is limited to
65,536 bytes, with bounded reads. Plain operational JSON remains valid;
existing operational TOML must be converted to JSONC. Filename extensions do
not select the parser; operational settings have no TOML dependency.
Within each layer, defaults apply first, then top-level `tui`, then the selected
profile. Theme colors accept `default`, snake-case ANSI names, `#RRGGBB`, or
`index:0` through `index:255`; see `config/base.jsonc` for all presentation keys.
The effective snapshot reports merged settings, not a relaxation of existing
tool/runtime safety caps (for example, the core 262,144-byte tool-output cap).

`defaults.runtime.max_arg_assembly_bytes` controls one tool call's JSON input
(default 524,288 bytes, range 1–1,048,576). Paths, JSON syntax and escaping
count toward this limit. For large files, create a small skeleton with
`host_write` and apply focused `host_patch` edits. Repeating `host_write`
replaces the file rather than appending to it.

Server lifecycle settings belong in `defaults.server` or `profiles.server.server`:
`max_connections` defaults to 64 (range 1–64), `max_sessions` to 128 (1–128),
`session_idle_seconds` to 1800, and `session_cleanup_interval_seconds` to 60
(both durations accept 1–86,400 seconds). Settings are applied at startup;
they do not change bind/authentication policy or tool permissions. Idle cleanup
still retains sessions with active work, streams, or external owners. Expiry is
checked periodically, so an eligible idle session may remain until the next pass.

Existing startup options can also have defaults under `defaults.launch` or the
selected profile's `launch`: `execution` (`local` or `container`),
`strict_tools`, `tools_root`, `server_port`, `server_tools` (`none` or `real`;
default `none`), `session_store`, and `auth_token_env` (an environment-variable
**name**, never the token). The server CLI accepts `--tools none` or
`--tools real` and defaults to `none`; with `none`, workspace tools and the
project catalog are disabled and no workspace path is exposed. The removed
`fake`/`fakes` values are rejected with guidance to use `none`/`--tools none`;
they are never reinterpreted as real tools. Container and benchmark selection
require `--tools real`. Container image references remain in the provider/model
config or CLI because that is where they are already stored. An explicit CLI
option wins; otherwise launch settings apply, then the existing built-in
behavior. For example, setting `execution` to `container` and the two image
references allows TUI startup without repeating `--execution container`;
`--execution local` still forces local execution. These are startup-only
defaults, not hot reload or permission-policy overrides. `strict_tools: true`
can tighten execution; config cannot disable strict mode selected by
`--strict-tools`.

Tool budgets belong in `defaults.tools` or `profiles.tui.tools` /
`profiles.server.tools`: `list_entry_limit` defaults to 10,000 entries (range
1–10,000), and `search_file_bytes` to 1,048,576 bytes per file (1–1,048,576).
These startup settings apply to both strict/development host tools and container
file tools; they do not change approval or filesystem scope. Listing may return
a truncated subset when the cap is exceeded; directory enumeration happens
before sorting, so the subset is not guaranteed to be the first sorted entries.
Search examines a bounded prefix and reports truncation; an incomplete final
UTF-8 character at the byte boundary is excluded from that prefix.
Container workers now require protocol version 2. Rebuild workload images from
this revision before using container tools; old images fail explicitly rather
than ignoring configured budgets (see [container build instructions](extensions/apps/container/README.md#build-and-checks)).

```sh
cargo run -p nxa-tui --locked --offline -- --tools-root /path/to/project
```

`--tools-root` names the project root. TUI and Headless keep their existing
root rules. With the server default `--tools none`, workspace tools and the
project catalog are disabled; no workspace is created or exposed. On Linux and
macOS, a standalone `nxa server` started with
`--tools real` and its required authentication token creates or reuses
`~/nxa-workspace` when no CLI or configured root is selected, instead of the
current directory. Callers that intend to use the current directory must pass
`--tools-root "$PWD"`. Command-line `--tools-root` overrides
`defaults.launch.tools_root`, and a missing or unusable explicitly selected
root fails startup without falling back to the default workspace. WebVM keeps
`/workspace`, container mode keeps its explicit selection, image, real-tool,
and authorization requirements, and standalone Windows Beta keeps its explicit
`--tools-root` and history requirements. The desktop app continues to reuse
its selected startup directory. This default-workspace behavior is not yet in
a published release. Real tools are live by default in development mode:
reads, listings, searches, writes, patches, and sandboxed `host_exec` inside
the project or temp directories need no approval, while file access to other
paths parks on an approval card (`a` allows once, `s` grants that directory
for the session, `d` denies). `host_exec` takes an `argv` array with no shell,
reads broadly except protected credential paths, writes only the project/temp
roots or a declared approved directory, and enables networking by default.
`--strict-tools` restores the strict policy: project-jailed reads with
per-call confirmation for writes and exec. File tools now bind access to
descriptors and stage same-directory replacements: new-file creation is
no-clobber, multi-hardlink mutations are refused, and supported metadata must
be preserved or replacement fails closed. Atomic visibility is not crash
durability; external-writer conflict detection is best-effort, not a universal
race guarantee. These filesystem changes have macOS evidence only; Linux
validation remains blocked. See the [migration record](docs/tasks/08-architecture-migration.md).

### Tool network access

**Migration:** local real tools previously denied networking. They now enable it
by default, in both development and strict modes. To retain the previous offline
  behavior, pass `--network disabled` to `nxa tui` or `nxa server`, or supply an
operational settings overlay before upgrading/restarting:

```json
{
  "revision": 1,
  "defaults": {
    "tools": { "network_access": false }
  }
}
```

```sh
nxa tui --network disabled
nxa server --network disabled --tools real --tools-root /absolute/project \
  --auth-token-env NXA_SERVER_TOKEN
# Or use the operational overlay, not the provider/model config.json:
nxa tui --config-overlay /absolute/offline.jsonc
```

`--network enabled|disabled` overrides the operational base/overlays. Duplicate
or invalid flags fail explicitly. `--print-effective-config` includes this CLI
override in `tools.network_access`. The policy is bound to new sessions at
startup; restarting or restoring a transcript does not revive old approvals.
There is no model-call network flag, live toggle, or unsandboxed retry.

Local online tools use host routing and can reach loopback, LAN/VPN, and metadata
services; Linux shares the host network namespace, including listener binding.
On macOS the added permission is outbound-only, not general inbound access.
Do not treat online local execution as hostile-code isolation or prevention of
source-code uploads. The filesystem sandbox, protected paths, cleared
environment, write scopes, deadlines, and approvals remain enforced. Strict
execution still prompts even when networking is enabled.

Container online mode keeps the existing experimental public-egress gateway,
host/LAN/metadata restrictions, and IPv6 denial. Offline mode creates that
gateway with `--network none`; workloads share the isolated namespace and retain
only local DNS readiness. It does not publish ports or use host networking.
Container security validation remains incomplete, particularly native Linux.

This is **tool offline mode**, not application-wide offline mode: provider
requests and discovery remain separate, and the Web server stays on
`127.0.0.1`. No provider/server tokens, SSH agent, or host proxy variables are
automatically passed to commands. Public dependency downloads may work while
authenticated registries, private Git, proxy-only environments, or external
cache directories still require separate support/approval. TLS verification is
not disabled. Cancelling a command cannot recall uploaded data or undo a remote
write; do not blindly retry uncertain network operations.

### Bounded file reads

`host_read` returns bounded UTF-8 **byte pages**, on both host and container
backends. Arguments are `path`, optional zero-based byte `offset` (default `0`),
and optional integer `limit` (default `8192`, range `4..16384` source bytes).
For example, `{"path":"CHANGELOG.md","offset":0,"limit":8192}` reads the
first page. When more bytes remain, the result has `truncated=true` and starts
with `[more; next_offset=N]`; continue with that exact `offset=N`. The header
is not file content. Pages may end mid-line, but never split UTF-8 characters
or skip unread bytes. Offsets are not line numbers; no line numbering or total
file size is reported. The output budget includes the continuation header and
may reduce the page size; a budget too small for a header plus one character
fails rather than emitting an unusable cursor. An offset inside a UTF-8
character is invalid; an offset at or beyond EOF returns empty content.
Reads do not snapshot the file, so concurrent edits can change later pages.
If later context compaction marks a result as a model-context projection, its
cursor still refers to the original page; re-read that page's original offset
to recover omitted middle content rather than treating the preview as complete.
Existing path scopes, protected-path restrictions, and jail checks still apply.

The TUI shows `host_read` and `host_list` as non-collapsible path/status rows,
including restored history. File contents and directory listings are not
displayed; the model still receives tool results and source-history persistence
is unchanged.

TUI presentation retains up to 512 KiB per entry and 4 MiB across entries,
including line bookkeeping. Longer entries show a truncation marker; older
entries may be removed when the aggregate budget is reached. Provider and tool
output budgets apply independently of these presentation limits.

Changing the environment in another shell does not change a running TUI's
credentials; restart it after changing credentials.

Completed exchanges are retained in memory for follow-up tasks within the
same session. `:session new` starts isolated context; `:session list` and
`:session switch <target>` manage up to 16 in-memory sessions. Retention is bounded
by context-item limits and the model's byte budget; oldest complete exchanges are
evicted when necessary, never individual tool-call/result pairs. Failed,
cancelled, and limited runs are not retained—even if a tool already changed
a file. Cancellation is not rollback; reread affected files before relying
on their state. Restarting loses in-memory history unless you restore a saved session.

### TUI shared and local saved sessions

On Linux and macOS, enter the directory you want to work in and run `nxa`.
The interactive TUI adds a new workspace to the shared project list using
the folder name. No Git repository, App setup or `tui.json` is required.
The effective tools root (normally the current directory) is the project:
aliases reuse the same entry, but a subdirectory is a separate project.

The catalog holds up to 32 projects. If it is full, review saved history
before removing an unused project in the App or Web client. Missing folders
keep their entries so that their sessions cannot pass to a different project.

To access existing sessions saved under the reserved `default` project,
set the following in `${XDG_CONFIG_HOME:-$HOME/.config}/nxa/tui.json`
(`NXA_TUI_CONFIG` overrides this path) **before** opening that workspace:

```json
{"revision":1,"session":{"source":"shared","shared_default_project":"/absolute/path/to/workspace"}}
```

Use the exact workspace directory. This assigns **all** `default` sessions
to that directory. Ambiguous mappings and `source: "local"`
stop startup. Close the session in one client before continuing in another.
For old, mixed or `.migration.json`-marked history, back up and reset the old
store; unsupported stores are not migrated or opened, and refusal leaves them
untouched ([clean-cut policy](docs/contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion)).

The macOS App uses `~/Library/Application Support/nxa/sessions`. On Linux,
to share the TUI's default store with the browser, run from the mapped workspace:

```sh
nxa server --session-store "${XDG_STATE_HOME:-$HOME/.local/state}/nxa/sessions"
```

For a custom
store (`session.shared_store` or `launch.session_store`), set
`session.shared_projects` to that server's `projects.json`. Project IDs are
specific to a catalog, so without it the TUI cannot register or open named projects.
Sessions bound to the reserved `default` project are hidden unless you
set `shared_default_project`. This maps **all** `default` sessions in the
source store to one workspace; use it only if they belong to that workspace.
Unknown or unbound sessions are excluded.

**Windows:** Native revision-6 shared history uses one private managed store
per verified NTFS checkout under the current user's Local AppData. The TUI
and its stdio child open the checkout store directly from the selected
workspace; `session.source = "local"` and custom shared-store paths are
rejected. Old, mixed or unsupported Windows snapshot/legacy layouts are
refused without modifying them; back up the old store and reset it manually.
The store layout and private access are described in the
[session-store contract](docs/contracts/04-session-store.md). Restoring never
replays tools or old grants.

Windows session inspection and maintenance use the verified project folder:

```powershell
$cli = '.\nxa-cli.exe'
$project = 'C:\path\to\checkout'
& $cli sessions list --project $project --limit 50 --json
& $cli sessions records SESSION_ID --project $project --after 0 --limit 50 --json
& $cli sessions delete-records SESSION_ID --project $project --seq 12,15 --dry-run
```

List/inspection and dry-run are read-only. Apply deletion with a terminal
confirmation or `--yes --if-version` using the exact returned version string
(`GENERATION:OFFSET:w6-...` on Windows). Standalone Windows Server history is
opt-in with `--history-default --tools-root DIR` plus `--tools real
--strict-tools`. Deletion is logical, not secure erasure.

**Unix custom store:** For a custom shared store or explicit default-project
mapping on macOS or Linux:

```jsonc
{
  "revision": 1,
  "session": {
    "source": "shared",
    "shared_store": "/absolute/path/to/server/session-store",
    "shared_projects": "/absolute/path/to/server/projects.json",
    "shared_default_project": "/absolute/path/to/workspace"
  }
}
```

This TUI-only preference file is separate from operational settings and the
provider/model document, so older server binaries never read or reject it.
Missing files default to `source: "shared"`; malformed or unknown fields fail
startup explicitly. Legacy TUI-local sessions and legacy snapshot imports are
unsupported; `:session import` is removed.

Use `:model` (or `:model set <id>`) to select a configured model. Startup prefers
the first recent, then favourite, then configured model. `Tab` in the composer
cycles `build`, read-only `plan`, and custom modes; `default_mode` initializes
the TUI. Headless defaults to `build` unless a leading `--mode` is supplied.
`:help` shows commands and keys; `:q` exits. Slash-prefixed text is not a session
command.

`Ctrl+R` toggles all provider-returned reasoning in the TUI. It is hidden by
default; the preference is saved in the user config and restored on next start.

The footer is the only run-status indicator: `idle`, `running`, tool execution,
approval waiting or the final outcome. Active model/tool work uses a cyan dot
spinner; waiting and finished states do not animate. It also shows the latest
task request's estimated input
tokens and percentage of its known context window (for example `~12.3K (12%)`),
then the version at the right edge. `~` marks an estimate, not a live token
count; missing input or window information is shown as `--`. Summary requests
do not replace the task estimate.

### TUI diagnostics

Interactive runs automatically retain metadata-only runtime diagnostics:

- macOS: `~/Library/Application Support/nxa/logs/tui-runtime.log`
- Linux/other Unix: `${XDG_STATE_HOME:-$HOME/.local/state}/nxa/logs/tui-runtime.log`

The current file and one rotated file (`tui-runtime.log.1`) each hold at most
1 MiB; older records are overwritten on rotation, with no age-based retention.
An empty `tui-runtime.lock` serializes writes/rotation across local TUI processes.
Directories are owner-only (0700), files owner-only (0600); unsafe existing log
paths cause startup to fail rather than following symlinks or broadening access.
Records over 4 KiB are refused. Later write failures produce a TUI notice and
fall back to stderr only when it is redirected, never to the TUI-owned terminal.

Records contain timestamps, host-generated run/turn identifiers, byte/count
metrics, context budgets, output-limit recovery decisions, and terminal outcome,
error category, source-persistence status, duration, and delivery metadata.
Provisional-stream limit records identify the exhausted budget and counters;
normal text or reasoning fragments are not limited by their individual count.
They do **not** contain prompts, response/reasoning text, tool arguments/results,
provider payloads, credentials, or error-message text. Logging does not change
retry policy or budgets. Logs are not conversation archives or saved terminal
checkpoints: “source history saved” in the completion line refers only to source
history, not a saved terminal outcome.

Server stderr includes timestamped HTTP errors and non-GET response summaries,
run admission, SSE attach and close reasons, inbox failures, and rejected
session restores. Server restore reads history within the store and runtime
limits; the next run applies the model's request budget after window discovery.
For retention failures, diagnostics include the history size and effective
limits. `initial_window_tokens=None` means the request budget printed at startup
is provisional. Request bodies, headers, query strings and raw paths are
excluded. On macOS desktop, these events are in `~/Library/Logs/nxa/server.log`.

### Automatic context management

All three provider protocols accept the same optional configuration fields.
At the document root, `context_management` defaults to:

```json
{
  "trigger_percent": 80,
  "target_percent": 10,
  "strategy": "summarize"
}
```

Percentages are integers and must satisfy
`0 < target_percent < trigger_percent < 100`; `target_percent: 5` is supported.
The other strategy value is `"truncate"`. A model entry may supply its own
`context_management` object, replacing the global policy. Omitted fields in
that object use the built-in defaults, not individual global fields.

The same `context_management` object accepts optional summary settings:

- `summary_model`: a configured model ID used for summary requests instead of
  the session model. Its provider/model must remain configured and enabled;
  when it is unavailable at run time, summaries fall back to the session model.
- `summary_max_output_tokens`: a positive output-token cap for summary
  requests. It must be smaller than the configured summary-model context window,
  and it also applies when the session model is used as fallback.
- `background_summary`: boolean opt-in for a pre-threshold summary computed in
  the background and held until compaction. Unused held summaries still consume
  provider tokens and may affect prompt-cache reuse; held work is discarded when
  the prefix, model, configuration, or opaque continuation changes.

When a separate summary model is selected, its own `context_window_tokens` and
`context_management` govern summary chunking and output reserve; it does not
inherit the session model's window. Context-window restoration also uses the
configured window's scaled byte bound instead of only the fixed 1 MiB guard.
Before model selection, headless `history.restore` retains up to the session
store's 16 MiB bound and the runtime item limit. Its 1 MiB reply shows only
the newest complete exchanges that fit. The next submit applies the selected
model's budget to the retained history.

A model entry may set `context_window_tokens`, for example `94208` for a
92 × 1024-token window. A provider may set the same field for its
`default_model` only; selecting another model does not inherit that limit.
Explicit model limits take precedence. For the official OpenCode Go endpoint,
nxa can also discover the selected model's context window from the public
models.dev catalog, without sending provider credentials to the catalog. This
requires network access and catalog metadata can change; a failed lookup or an
unknown model leaves the window unknown. Discovered limits are held in memory,
not written into the user config; catalog metadata does not guarantee the
serving instance's effective limit. Set an explicit limit when the service
requires a different one. Ollama uses its own model metadata.
Catalog discovery uses `context_discovery_timeout_seconds` (10 seconds by
default); an explicit shorter timeout remains in effect. TUI diagnostics record
the lookup outcome, elapsed time and discovered window, without credentials or
response contents. Provider diagnostics never write directly to an interactive
terminal; additional request details are available when stderr is redirected.
Zero, explicit null, and invalid types are rejected.

TUI/server pass these settings through the provider interface; the runtime
snapshots them at admission. A known window enables automatic reduction before
model requests. `summarize` uses an additional tool-free model turn to replace
eligible completed history with derived memory; `truncate` removes eligible
history without an extra model call. The target is best-effort: current tasks,
recent exchanges, and evidence of uncertain tool effects take precedence over
the requested percentage. Required instructions and tool definitions also
consume the window, so a 5% target may not be reachable.
Uncertain execution records remain intact, but do not block removal of later
safe, paired exchanges or separate completed tasks. If safe history reduction
still leaves window pressure, the model-only request view shortens older tool
output bodies to a UTF-8-safe head/tail preview (up to 2 KiB plus an explicit
omission notice). Within this model-only preview, call identities/arguments,
status, effects, evidence, and provider-required reasoning remain unchanged;
the latest complete tool group is normally not shortened. Deterministic
pre-compaction pruning is separate: it may replace large arguments of calls
with an observed, certain outcome by a bounded reference (including in the
newest completed group), while keeping that group's result bodies and all
uncertain-effect arguments intact; original source records remain available.
If projection still leaves less than the normal generation reserve, the request view also shortens the latest complete tool group's output
bodies as an emergency fallback, with the same metadata and omission markers.
Emergency previews shrink from 2 KiB down to 128 bytes of head/tail text per
result as needed; the omission notice is additional to that budget.
Projected output is marked truncated, and unknown effects
remain unresolved, never permission to retry. The source records are not
rewritten by this projection. Unknown windows and opaque provider continuations
do not enable it. If the retained evidence still exhausts the window, the run
stops rather than silently discarding it.

When compaction would leave only internal context after a new prompt, nxa
places that context before the prompt in the model request. This prevents
providers from treating it as a partially written answer. An exact echo of
retained evidence or derived memory is rejected as a protocol error rather
than saved as a successful reply.

Input occupancy is an estimate, not a tokenizer-exact measurement or cumulative
run usage. It includes instructions, runtime notes, conversation/reasoning, and
tool schemas. Output tokens have a separate ceiling from response/tool bytes;
runtime reserves generation headroom rather than always requesting the legacy
byte-derived token limit. Normal turns reserve up to one quarter of the window,
capped at 65,536 output tokens; internal summaries default to at most 4,096
output tokens (configurable with `summary_max_output_tokens`) and 8 KiB of
retained derived memory. A single generation can still reach its output limit.

If a model spends its entire output budget on reasoning, nxa can request
`low` effort once on the official DeepSeek Chat endpoint or OpenCode Go's
`deepseek-v4.1-flash` Chat endpoint. It keeps your output cap. If lowering
effort is unavailable, already configured, or the retry also runs out,
try a narrower task or switch models. A discarded response never authorizes
its proposed actions. Hiding reasoning only changes the display.

The initial input estimate has a 25% safety margin, increased when final
per-request provider input usage shows underestimation. Summary calls consume
model turns, usage, and run time like normal requests; their text is internal
derived memory, not a new user-facing answer or execution evidence. If a safe
summary cannot fit, fails validation, or leaves too little budget for continuing,
the runtime may fall back to safe truncation with an explicit omission notice.
Cancellation, deadline expiry, and exhausted limits do not authorize another
model call. Memory is bounded and session-local, not durable storage.

Window provenance distinguishes configured, provider-reported, and
model-metadata values. Configured `context_window_tokens` always wins. For
Ollama endpoints (port `11434` or a hostname containing `ollama`), the adapter
makes one bounded, best-effort read-only Ollama `/api/show` request when no
window is configured:
it prefers the model's `num_ctx` parameter, then falls back to an architecture
`context_length` field. This does not load a model or change Ollama settings.
Other protocols/providers, unsupported metadata, and discovery failures leave
the window unknown; no model-name inference is used. The discovered value is
cached for that selected model in the TUI process but is not written to config.
Unknown windows retain byte/item protections and do not claim token occupancy.
No live benchmark runs are started by this feature.

## Test a real LLM (local Ollama, end to end)

The deterministic tests live in `cargo test -p nxa-openai --locked --offline` (loopback
mock, no external API). To run a live model, use an OpenAI-compatible
endpoint such as Ollama. HTTPS uses native TLS on macOS and Windows x64 MSVC
and the system `openssl` executable elsewhere, with certificate and hostname verification.

```sh
ollama pull llama3.1
export OLLAMA_API_KEY=dummy   # local Ollama ignores it; the credential gate still requires it set
export NXA_SERVER_TOKEN="$(openssl rand -hex 32)"
export NXA_CONFIG="$(mktemp)"
cat > "$NXA_CONFIG" <<'EOF'
{
  "revision": 2,
  "providers": [
    {
      "id": "ollama",
      "display_name": "Ollama (local)",
      "adapter": "direct",
      "protocol": "chat_completions",
      "endpoint": "http://localhost:11434/v1",
      "credential": {"env": "OLLAMA_API_KEY"},
      "default_model": "llama3.1"
    }
  ],
  "models": [
    {"id": "local", "provider": "ollama", "name": "llama3.1"}
  ],
  "favourites": ["local"],
  "recent": []
}
EOF
# TUI alternative: run this instead of the server in the same shell:
# cargo run -p nxa-tui --locked --offline -- --tools-root /path/to/project
cargo run -p nxa-server --locked --offline -- --port 8471 --config "$NXA_CONFIG" --auth-token-env NXA_SERVER_TOKEN
```

The temporary config is selected for this shell's runs; remove it after use,
or copy it into your chosen persistent config location. Live calls require
Ollama running locally. The server listens only on `127.0.0.1`; configured
providers or real tools require the 64-hex-character bearer token. This token
grants server-wide route access, including approvals; session IDs are not
credentials. Free also requires local server authentication. `POST /sessions`
without a provider returns `400` and never initiates inference.

Open `http://127.0.0.1:8471/` for the embedded web client (no separate
frontend install or build). It connects to `/health`, `/config`, and `/projects`
on load, lets you choose a configured model and project, creates a session on
the first message, and then uses the loopback HTTP and SSE APIs for the live
transcript, tool activity, approvals, cancellation, usage, and terminal outcome.
On an initial authenticated connection with no selectable configured model,
Provider setup opens while [Free (Auto)](#free-auto) remains available in the
model menu after consent; no simulated conversation starts.

On narrow screens, choose the project in the top bar before starting a
conversation. Tap **+** for **Attach files**, **Commands** (with an empty
draft), **Project files**, or **Model options**. During a run the send button
becomes **Queue** and a stop control appears; there is no separate Steer
button. In the composer, Enter steers the active run, Cmd+Enter (macOS) or
Ctrl+Enter queues the message for after the run, clicking send also queues,
and Shift+Enter adds a newline. Tap the shield or lock to review the next
task's mode when the server allows switching.

Start a message with `/` to open composer commands. In a local project, type
`@` to browse its files and folders. Use the arrow keys to select a suggestion,
Enter to confirm, Tab to enter a selected folder, and Escape to close the menu.
Selecting a file inserts its project-relative path; it does not read the file
or attach its contents.

With a configured model selected, click **+**, use `/attach`, or paste a file
with Ctrl+V / Command+V when the browser exposes it as a clipboard file.
Attachments stay in the draft until Send, Queue, or steering. The server
accepts up to four UTF-8 text files (24 KiB total) and sends their contents as
reference text to the selected model; they can also remain in saved
conversation history.
The composer accepts up to four PNG or JPEG images in the same message, with
individual previews. You can mix them with text files. Images up to 10 MiB
are sent unchanged; larger images are resized and converted to JPEG in the
browser before upload. The combined image upload limit is 20 MiB.
No model option is required: nxa sends images in the selected protocol's
native format. The service may ignore an image or reject a request if the
model does not support it; nxa does not silently resend without the image.
Use Send or Queue for images; steering accepts text only. Up to 192 KiB of
image data per message is retained for later turns. Remaining images are
available in the current run only; saved history shows attachment markers.
Ordinary text pastes are unchanged. Other binary documents are not supported.

Use `/skills` to browse and preview local user Skills in the authenticated Web
client or macOS app. In the TUI, use `:skills` to list them and
`:skills user:<name>` to preview one. Place each `SKILL.md` in `skills/<name>/` next to the nxa
configuration file. Previewing alone does not send a Skill to the model.
Choose **Use for next task** in the Web preview, or use `:skills use user:<name>`
in the TUI (`:skills clear` to remove it). The selected body is read when the
task starts and is supplied to that run only, not saved or automatically
replayed as conversation history. Web Skills use Send or Queue, not steering.
Automatic selection and project Skills are not enabled.

Use the tool-mode badge beside the run status to select **Read only** for
planning without edits or commands. **Auto in project** uses the server's
existing development permissions; strict and container setups keep their own
default labels and rules. Changing the badge affects new submissions only,
not active or already queued runs.

The macOS and Linux release scripts enable
`nxa-cli/session-tasks-internal` by default: new local development sessions
on macOS/Linux can expose background-command views. Web provides `/tasks`
and a task count button to open **Background commands** for explicit output
inspection, paging and stop. In the stdio TUI, use `:tasks` or `/tasks`; the
header shows a running count. Use ←/→ to select a task, `o`/`e` for
stdout/stderr, `n` for the next page, `s` then `y` to confirm stop, and `r` to
return to the list. Reading output never consumes completion delivery. Output
paging keeps valid UTF-8 characters intact; discarded or invalid bytes are
shown lossily. `Ctrl+B` foreground transfer, in-process TUI task views and
restored-session task views are not implemented.

Running a workspace command in the background follows the same approval
rules as running it in the foreground. The agent can list, read, wait for
or stop tasks in the same live session without another prompt. `steer`
reports completion to the current run. `queue` requires explicit approval
because it can start a new read-only model turn and incur additional charges.

Real local tools remain an explicit startup choice; the web page cannot switch
on tools at runtime. Use, for example:

```sh
nxa server --tools real --tools-root /absolute/project \
  --auth-token-env NXA_SERVER_TOKEN
```

Open **Settings** to enter the 64-hex-character bearer token. Projects form a
tree in the left sidebar; expand a project to reach its sessions. The **+**
beside a project starts a new session in that project, while the **+** in the
Projects heading opens the project section in Settings, where roots are added or
removed. Use **Choose folder…** to open a native directory dialog on the computer
running the server; the path is read-only in the Web form and no files are
uploaded. The project name is optional and defaults to the folder name. Native
selection requires a macOS desktop session, or Linux with `zenity` or `kdialog`;
headless servers and unsupported platforms report an explicit error. Only one
dialog can be open at a time, with a two-minute timeout. Cancelling keeps the
current selection, and choosing a folder does not register it until **Add project**.
A project is an existing absolute directory used as the session's local
tool root. The server refuses the filesystem root, the user's home or an
ancestor, common system roots, and known credential directories. Projects are
stored in `projects.json` next to the configured `config.json`, with owner-only
permissions; removing a project is refused while a retained session still
references it. Starting a new session in a different project while a session
exists asks for confirmation first.

In **Settings → Providers / Models**, choose **Add** or **Edit** to open a
dedicated editor; **Cancel** returns to the list. Unsaved edits are protected
when replacing a draft or leaving the page. Advanced limits/thinking are
collapsed unless the edited entry already has overrides. A provider's **+ Model**
action opens a new model with that provider selected. Local IDs cannot be renamed,
and a new entry cannot silently overwrite an existing ID.

When adding a provider, pick OpenCode Go, DeepSeek, OpenAI, Ollama, Anthropic,
or OpenRouter, then enter the service's API key. nxa reads the service's model
directory; choose a default model and save to add it to the composer. Local
Ollama lists installed models without a key. Listing does not send a chat or
guarantee access to every listed model. **Add model** defaults to **From
provider**: select a provider to load and search its directory. Select
**Custom** to enter an exact API model ID instead, or **Custom endpoint**
when creating a provider that is not covered by the presets.

Providers support environment-variable credential references or an API key saved
privately on the server. Stored keys are never returned to the browser. Providers
can be deleted once all referencing models are reassigned or removed.
Configuration edits apply to the next run, including in an already open
conversation. Changing to a different model in the composer of an existing
session requires history to be enabled (`--session-store` on Unix; on Windows
standalone Server uses `--history-default --tools-root DIR`). Active runs and
project tools are unchanged.

After a successful connection, the bearer token is saved in same-origin browser
storage and reused on launch. Disconnect removes it; invalid saved credentials
are cleared on authentication failure. Same-origin scripts can read it, so use
only a trusted local browser profile. If storage is unavailable, the connection
works in memory only. **Settings → Appearance** offers clickable palette previews:
Graphite, Midnight, Forest, Ocean and Amethyst (dark), Paper, Sand, Blossom and
Lavender (light), or System to follow the device. Changes apply immediately and
are remembered in this browser; the radio cards also support arrow-key selection.
Use **Settings → Appearance → Language** to follow the browser language or
choose English or 简体中文. The interface changes without reloading the page;
chat content is unchanged.
The static shell is public, but API authentication and Host/Origin checks remain
enforced. Assistant text renders a bounded Markdown subset (headings, emphasis,
lists, quotes, fenced code, tables, and safe links); raw HTML, images, and syntax
highlighting are not rendered. Start the server with `--session-store DIRECTORY`
to enable the saved-session project tree, transcript restore, and continuation
across reloads or server restarts. The browser remembers the current session id
and its provider/model/project binding; a different browser must select valid
bindings. An active run is not resumed or cancelled by closing the page. There is
no file browser. Assets are embedded uncompressed; release compression and
long-lived asset caching are not implemented.

In the server terminal, keep the generated token available through your
secret manager or another secret-safe channel. In the client terminal, read
it without echoing or putting it in shell history (then export it):

```sh
read -s NXA_SERVER_TOKEN
export NXA_SERVER_TOKEN
```

Workspace tools default to `--tools none` and stay disabled unless
`--tools real` is also passed. This
creates a private, temporary curl config so the expanded credential is not
present in curl's command-line arguments. The trap removes the file on exit:

```sh
umask 077
AUTH_CONFIG=$(mktemp)
trap 'rm -f "$AUTH_CONFIG"; unset NXA_SERVER_TOKEN' EXIT
printf 'header = "Authorization: Bearer %s"\n' "$NXA_SERVER_TOKEN" > "$AUTH_CONFIG"
SID=$(curl -s --config "$AUTH_CONFIG" -X POST localhost:8471/sessions -d '{"provider":"ollama","model":"local"}' \
  | python3 -c "import json,sys; print(json.load(sys.stdin)['session'])")
RID=$(curl -s --config "$AUTH_CONFIG" -X POST localhost:8471/sessions/$SID/runs -d '{"input":"say hi in five words"}' \
  | python3 -c "import json,sys; print(json.load(sys.stdin)['run'])")
curl -sN --config "$AUTH_CONFIG" localhost:8471/sessions/$SID/runs/$RID/events
```

Expect the model's text, then a terminal `completed`. If a tool call requires
confirmation, an `approval-required` event appears: approve it with its
exact ids (`POST .../approve {"approval":"...","call":"..."}`) and the
run continues. External-path approvals additionally accept
`"scope":"session-directory"`, which grants the runtime-published directory
for that session only. Real file tools additionally need
`--tools real` and its required auth token (`--tools-root` selects a workspace
explicitly; a standalone Linux/macOS server otherwise uses
`~/nxa-workspace`, as described above). In development mode by default
(`--strict-tools` for the strict policy), project/temp operations are
automatic, other paths need approval, and paths to protected credential
files are refused.

Session provider/model selection is fixed at creation. The `model` field is a
configured model ID (`local` here), not arbitrary vendor text. Run submissions
may omit selection or repeat the binding; conflicting selections fail `400`.
The server does not expose the TUI/headless agent-mode selector.

API sanity check that does not invoke a model:

```sh
curl -s --config "$AUTH_CONFIG" -X POST localhost:8471/sessions -d '{"provider":"ghost"}'       # 400 unknown
```

To test the `503` credential gate, stop the server, unset `OLLAMA_API_KEY` in
its environment, restart it with the same config, and try to create the Ollama
session again. Session creation fails before any provider network request.

## Use a hosted model

Same configuration shape with an `https` endpoint; export the referenced
variable **before starting** (TUI or server) in the same shell. The value
is referenced by name only, never embedded in JSON. Replace the endpoint and
model placeholders with values supported by your service:

```json
{
  "revision": 2,
  "providers": [
    {
      "id": "hosted",
      "display_name": "Hosted provider",
      "adapter": "direct",
      "protocol": "chat_completions",
      "endpoint": "https://YOUR_PROVIDER_HOST/v1",
      "credential": {"env": "HOSTED_API_KEY"},
      "default_model": "YOUR_MODEL_NAME"
    }
  ],
  "models": [
    {"id": "hosted-model", "provider": "hosted", "name": "YOUR_MODEL_NAME"}
  ],
  "favourites": ["hosted-model"],
  "recent": []
}
```

Set `HOSTED_API_KEY` securely in the launching shell, then use
`:model set hosted-model` in the TUI; requests are billable. Follow-up tasks
reuse bounded context. Thinking/continuation data is protocol-specific;
unsupported replay is rejected, not silently rewritten.

For Responses or Messages, use `openai_responses` or `anthropic_messages` and
the corresponding service base URL/model. Chat Completions appends
`/chat/completions`; Responses and Messages append `/responses` or `/messages`
when the base ends in `/v1`, otherwise `/v1/responses` or `/v1/messages`.
Do not supply the complete request URL as the base. These adapters have offline
fixtures; verify the particular service/model before relying on compatibility.

## Perf harnesses

```sh
python3 tools/perf/startup.py <binary> --mode warm --json /tmp/perf.json -- --args
python3 tools/perf/readiness.py <binary> --help
```

Cold-cache runs need an explicit user-supplied `--purge-cmd`; without one they are labeled unprepared-cache, never genuinely cold. Cancel/input observations are observational markers only, not lifecycle proof. Details in `tools/perf/README.md`.

## Coverage (optional)

Coverage is measured on demand, not a published fixed percentage. Compile and
test with `RUSTFLAGS='-C instrument-coverage'`, directing `LLVM_PROFILE_FILE`
to a fresh private directory with a `%p.profraw` filename. Merge profiles with
`llvm-profdata`, then report against the corresponding instrumented test
executables with `llvm-cov`. Both LLVM tools must match the Rust compiler's
LLVM version; macOS `xcrun` tools are usable only when they match. Do not mix
profiles or executable artifacts from different builds. This is separate from
the routine default-feature test workflow.

## What NOT to expect

- Provider transport covers HTTP and verified HTTPS
  with protocol-specific streaming SSE; Gemini, external plugins,
  and durable history are not implemented (ephemeral store only).
- Recorded performance numbers are historical characterization, not acceptance evidence; PTY/idle/streaming baselines are still pending.
- No Linux security-readiness or complete descendant-cleanup claim: the
  migration record's platform blockers and cleanup limitations still apply.
- CI has Ubuntu/macOS checks; exact toolchain pinning is still open. Coverage
  tools must match the Rust compiler's LLVM version; Xcode tools may not match.
