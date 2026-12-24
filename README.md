<p align="center" role="img" aria-label="nxa">
  <samp>
    🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;████████&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;████████&nbsp;&nbsp;<br />
    &nbsp;&nbsp;&nbsp;🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██<br />
    &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;🟩&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;████████<br />
    &nbsp;&nbsp;&nbsp;🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██<br />
    🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;████████
  </samp>
</p>

<p align="center">
  <strong>Nano eXecution Agent</strong><br />
  <em>Small by design.</em>
</p>

<p align="center">
  <img src="docs/icons/nxa-floppy.svg" alt="nxa floppy disk labeled 1.44 MB" width="216" /><br />
  <strong>One Mac download. Five ways to run.</strong><br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="License: MIT" /></a>
  <a href="docs/tasks/08-architecture-migration.md"><img src="https://img.shields.io/badge/Stage-0.5.2--beta.1-orange.svg" alt="Stage: Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <strong>English</strong> · <a href="docs/i18n/README.zh-CN.md">简体中文</a> · <a href="docs/i18n/README.zh-TW.md">繁體中文</a> · <a href="docs/i18n/README.ja.md">日本語</a> · <a href="docs/i18n/README.ko.md">한국어</a> · <a href="docs/i18n/README.de.md">Deutsch</a> · <a href="docs/i18n/README.fr.md">Français</a> · <a href="docs/i18n/README.es.md">Español</a> · <a href="docs/i18n/README.ru.md">Русский</a> · <a href="docs/i18n/README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

One Rust runtime powers a native terminal, an embedded Web client, and native
desktop launchers for macOS and Windows. Stream model responses, work in local
projects, and pick up saved conversations without a separate frontend build.

[Download](https://github.com/immane/nxa/releases) · [Quickstart](QUICKSTART.md) · [Documentation](docs/index.md) · [Testing](docs/testing.md)

**Terminal · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

Run `nxa` in your project. Choose [Free (Auto)](QUICKSTART.md#free-auto)
for anonymous online inference, or choose a provider and paste your API key.
Free sends context to Kilo or Vireonix; free providers may log prompts
or use them for training.
Local Ollama skips the key. Use `/connect` to add another provider
and `:model` to switch models. [Installer details and beta fallback](QUICKSTART.md#install-the-terminal).

> Optional standalone command tools for Git review, project checks, documentation
fetch, multi-language code navigation, and an MCP bridge live in
[`plugins/`](plugins/README.md). Experimental application-level extension
support, the Goal reference host, and TypeScript/Python SDKs live in
[`extensions/`](extensions/README.md).

## See it in action

<p align="center">
  <img src="docs/images/demo.gif" alt="nxa terminal demo" width="45%" /> &nbsp; <img src="docs/images/tui.png" alt="nxa terminal demo" width="45%" />
  <br />
  <strong>Terminal</strong> — A keyboard-first workspace for coding and reviewing changes.
</p>

<p align="center">
  <img src="docs/images/web.png" alt="nxa embedded web client" width="45%" /> &nbsp; <img src="docs/images/appearance.png" alt="nxa embedded web client" width="45%" />
  <br />
  <strong>Web &amp; desktop</strong> — A visual workspace for projects, conversations, and settings.
</p>

## Fast and small

| What we measured | Result |
| --- | --- |
| Warm TUI launch to composer input response, median | **32.3 ms** on macOS arm64 · **12.4 ms** on Linux x86_64 |
| Local integrated macOS arm64 build | **1,426,561 bytes** (~1.36 MiB) DMG, including the APP / WEB / SERVER / CLI / TUI |

Startup figures come from 30 runs per reference host and exclude model latency.
The macOS first-execution security scan is reported separately. The DMG size is
a local measurement, not a guarantee for every release build.
[Startup evidence](docs/tasks/04-m0-gates.md) · [Package sizes and compatibility measurements](docs/measurements.md)

## What you can do

- **Connect a model.** Stream with Chat Completions, OpenAI Responses, or
  Anthropic Messages. Web presets include OpenCode Go, DeepSeek, OpenAI, Ollama,
  Anthropic, and OpenRouter.
- **Work in a project.** Read, search, and edit files; run sandboxed local
  commands. Switch to read-only Plan mode for investigation.
- **Keep a conversation.** Restore saved history in the TUI or in Web/desktop
  with server persistence enabled. Restoring history never resumes execution
  or replays tool calls.
- **Keep working while the agent runs.** In Web/desktop, queue prompts, steer
  at the next safe model-request boundary, or ask a standalone `/btw` question.
  Eligible local Web/desktop Build sessions can delegate read-only exploration
  and, by default, Edit Helpers that patch disjoint files with host-enforced
  ownership; the TUI collects read-only helper results explicitly.
- **Extend with local tools.** Web and desktop can import JSON manifests of
  local commands under Settings → Plugins. Enabled tools run in the existing
  project sandbox; calls require approval by default, and session-based tools
  can be approved for one task or the live session.
- **Add code navigation and MCP tools.** Optional Node.js tools add Git review,
  project checks, documentation fetch, multi-language LSP navigation, and a
  bridge for selected stdio MCP tools, one-shot or session-based. They are not
  bundled or loaded automatically.
- **Embed nxa in a trusted application.** A host-installed, opt-in extension
  control plane (`nxa-extensions` plus the opt-in Server HTTP/SSE adapter)
  provides opaque project/model-bound grants, bounded receipts, snapshots,
  queue/steer/cancel, explicit restore, and projected event observation. It is
  disabled by default, is not a model-facing tool, and exposes no approval
  surface.
- **Use containers when needed.** Container execution is opt-in and experimental.
  Local execution is the default.

## Get started

For manual installation, choose a package from [GitHub Releases](https://github.com/immane/nxa/releases).
All three include the terminal, Server with embedded Web, and Headless.

| Platform | Download | Start |
| --- | --- | --- |
| macOS, Apple Silicon | `.dmg` | Drag `nxa.app` to Applications. For the terminal, run `/Applications/nxa.app/Contents/Resources/nxa tui`. |
| Linux, x86_64 | `.tar.gz` | Extract it, run `python3 install.py "$HOME/.local/bin"`, then run `nxa tui`. No desktop launcher. |
| Windows 11, x64 | `.zip` | Extract the whole ZIP. Run `.\nxa-cli.exe tui` in PowerShell, or open `nxa.exe` for the desktop beta with [WebView2 and MXC](packaging/windows/README.md). |

**Linux and macOS:** [map your workspace](QUICKSTART.md#tui-shared-and-local-saved-sessions)
before launching the TUI. For revision 5 history, read the
[upgrade instructions](docs/contracts/04-session-store.md#moving-from-revision-5)
first. The standalone conversion script supports macOS only.

**Windows beta:** use the terminal on a fresh install. The desktop's pinned MXC
download is not published yet, so desktop startup requires an existing verified
installation of that component.

Source archives and the package SHA-256 hashes are listed on the release page.
See the [Quickstart](QUICKSTART.md) for source builds and setup. On Unix,
`nxa config` opens the provider and model wizard. To use the browser client,
run `nxa server` (Windows: `.\nxa-cli.exe server`) and open
`http://127.0.0.1:8471/`. Real project tools require explicit configuration;
see [Web setup](docs/design/14-web-client.md).

## Architecture

One engine serves two transports. `nxa-bootstrap` resolves configuration,
credentials, tools, policy, and the selected session store, then assembles a
session and returns its `nxa-runtime` handle. The loopback HTTP/SSE Server
adapter serves the browser and the desktop app. Packaged TUI builds drive a
private Headless child over the stdio protocol in `nxa-wire`; ordinary Cargo
builds keep the in-process backend for development.

The core defines types and contracts. The runtime owns execution and policy;
transports, providers, tools, and storage connect through narrow interfaces.
The optional `nxa-extensions` crate owns the transport-neutral extension
domain: host-issued scoped grants and receipts, bounded event projection,
reconciliation, and closed protocol helpers. Its HTTP/SSE adapter is isolated
in the Server and enabled only through an explicit host API; `nxa-headless`
keeps its separate v1 stdio profile and never installs that control plane.
Current multicall releases expose a live, tool-free
[`nxa run`](QUICKSTART.md#run-one-prompt-from-the-command-line); older
packages do not. The [shared engine task](docs/tasks/17-shared-engine-bootstrap.md)
records the transport split and packaging stages.

```mermaid
flowchart TB
    TUI["TUI<br/>Terminal presentation"]
    Web["Web / desktop app<br/>Browser or system webview"]

    subgraph Transports["Transport adapters"]
        Headless["Headless stdio adapter<br/>Private pipes + nxa-wire frames"]
        Server["Server HTTP/SSE adapter<br/>Loopback, auth, static Web assets"]
    end

    Bootstrap["nxa-bootstrap<br/>Config, credentials, tools, policy, store"]
    Core["Domain core<br/>Types, transitions, contracts"]
    Runtime["Agent runtime<br/>Policy, lifecycle, cancellation"]
    Context["Context engine: nxa-context<br/>Estimation, safe reduction, memory projection"]
    Provider["Provider adapters<br/>Protocol and direct/relay routing"]
    Tools["Tool execution adapters"]
    Container["Container environment crate<br/>Gateway, worker, allocation, lifecycle"]
    Store["nxa-session<br/>TUI default; server opt-in"]
    Builtin["Built-in Rust coding tools"]
    Bridge["Command plugin adapter<br/>Manifest + sandboxed runtime"]
    Plugins["User-installed local commands<br/>checks, LSP, MCP bridge"]
    App["Optional application host / SDK<br/>TypeScript or Python, private child or scoped HTTP"]
    Extension["nxa-extensions<br/>Scoped grants, receipts, observation, protocol"]

    TUI <-->|Commands / events| Headless
    TUI -. "in-process development backend" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|Session assembly| Runtime
    Bootstrap -. "opt-in container composition" .-> Container
    Bootstrap -->|"Opens selected store"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime <-->|Provider port| Provider
    Runtime <-->|Tool port| Tools
    Container -. "File and command executors" .-> Tools
    Runtime <-->|Store port| Store
    Tools -->|Direct calls| Builtin
    Tools --> Bridge
    Bridge -->|"Bounded argv or stdin"| Plugins
    App -. "private stdio child + SDK" .-> Headless
    App -. "scoped HTTP/SSE" .-> Server
    Server -. "host-installed adapter<br/>disabled by default" .-> Extension
    Extension -.-> Core
```

<details>
<summary>Container topology</summary>

```mermaid
flowchart LR
    Runtime["Bootstrap / runtime<br/>local or opt-in container tools"]
    ContainerTools["Feature-gated container adapters<br/>file tools + host_exec"]
    Session["Disposable or managed allocation<br/>run leases, Plan / Build, quarantine"]
    Transport["Bounded Docker CLI transport"]
    Owner["Owner-only state record<br/>fail-closed on leftovers"]
    Daemon["Local Docker Engine<br/>or Docker Desktop VM"]
    Gateway["Gateway container<br/>nftables + DNS"]
    Workload["Build or Plan workload container<br/>keeper + worker"]
    Workspace["Selected host projects<br/>primary + explicit extra mounts"]

    Runtime -->|"explicit container selection"| ContainerTools
    ContainerTools <--> Session
    Session --> Transport
    Session --> Owner
    Transport <--> Daemon
    Daemon --> Gateway
    Daemon --> Workload
    Workload -. "shares network namespace" .-> Gateway
    Workspace -->|"read-only or read/write bind"| Workload
```

</details>

<details>
<summary>Agent execution sequence</summary>

The sequence shows persistence enabled; the final checkpoint does not imply
crash-resumable execution.

```mermaid
sequenceDiagram
    autonumber
    participant UI as Frontend
    participant Runtime
    participant Provider
    participant Tool
    participant Store as Session store

    UI->>Runtime: Submit task
    Runtime-->>UI: RunStarted

    loop Model/tool cycle within limits
        Runtime->>Provider: Request bounded turn
        loop Stream fragments
            Provider-->>Runtime: Normalized deltas
            Runtime-->>UI: Batched text / previews
        end
        Provider-->>Runtime: Complete turn

        opt Complete turn requests tools
            loop Each call in declared order
                Runtime->>Runtime: Validate and authorize
                opt Approval required
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: Approve the exact call
                end
                opt Persistent side-effecting call
                    Runtime->>Store: Record operation intent
                    Store-->>Runtime: Durability acknowledged
                end
                Runtime->>Tool: Execute scoped call
                Tool-->>Runtime: Outcome and effect state
                Runtime->>Store: Record turn and outcome
                Runtime-->>UI: ToolFinished
            end
        end
    end

    Runtime->>Store: Save final checkpoint
    Store-->>Runtime: Persistence status
    Runtime-->>UI: RunFinished
```

</details>

### Extensions

Built-in tools run in process, or inside the workload when container execution
is selected. Web and desktop can import local command-tool manifests under
**Settings → Plugins**. v2 manifests receive schema-validated
JSON on stdin, plugins run with a private `TMPDIR` and `HOME`, and macOS can
grant a v2 plugin one read-only runtime directory. Session-based tools can be
approved once, for the task, or for the live session. Grants are scoped to one
tool and are not restored from history.

The optional Node.js tools in [`plugins/`](plugins/README.md) add Git review,
project checks, documentation fetch, multi-language LSP navigation, and a
bridge for selected stdio MCP tools. The core does not implement general MCP
support, and there is no browser-code plugin API; browser automation is
available through a selected MCP service. See the
[plugin guide](docs/design/04-tool-plugins.md).

For application-level control, [`extensions/`](extensions/README.md) separates
the shared language-neutral protocol from per-language code:

- [`extensions/protocol/`](extensions/protocol/) holds the revisioned schema
  and conformance/wire fixtures.
- [`extensions/typescript/`](extensions/typescript/README.md) holds the
  TypeScript SDK, reference Goal host and policy, deterministic
  coding-evidence/verifier helpers, and Node tests.
- [`extensions/python/`](extensions/python/README.md) holds the dependency-free
  `nxa_sdk` Python package for private stdio child sessions and scoped
  HTTP/SSE, with standard-library-only tests.

The experimental `nxa-extensions` crate is a transport-neutral domain for
host-issued, project/model-bound grants, bounded receipts and an optional
private durable ledger, event projection and reconciliation, and closed
protocol helpers. The Server owns only the opt-in HTTP/SSE adapter, enabled
through an explicit host API; it is disabled by default, has no CLI,
configuration, or model-tool activation path, and exposes no approval surface.
`nxa-headless` keeps its separate v1 stdio profile. Grants and tokens remain
memory-only; a trusted host may optionally open a private durable ledger for
bounded receipts and generation floors. Tested operations cover session
create/restore, read-only submit, queue/steer/cancel, snapshots, and projected
observation.

The Goal example runs as trusted local foreground code over a private read-only
Headless child with explicit reviewed recovery and context rotation. It is not
a sandbox or bundled component, and the manifest/evidence helpers are
test-backed building blocks rather than an automatic third-party loader. See
the [extensibility design](docs/design/17-extensibility.md),
[control contract](docs/contracts/07-extension-control.md), and
[task record](docs/tasks/20-extensibility.md).

## Tests and evidence

- **CI:** workspace tests on macOS and Ubuntu, plus formatting, Clippy, docs,
  and offline benchmark-tool checks.
- **Separate checks:** Web regressions, Node command-plugin and TypeScript
  extension tests, Python SDK tests, offline release-packaging tests, and
  macOS launcher smoke tests. Docker checks that need a provisioned environment
  are opt-in. See the [testing guide](docs/testing.md).
- **Measured workloads:** [M0 reference evidence](docs/tasks/04-m0-gates.md),
  [SWE-bench run history](docs/research/agent-benchmarks.md), and the
  [16K context experiment](docs/tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments).
  These are scoped results, not an overall success rate.

## Safety and Trust

The server binds to loopback. Configured providers and real tools require
authentication; local command execution requires an OS sandbox. Development
mode allows project/temp operations and asks before external access;
`--strict-tools` also confirms mutations and commands. Plugin task and session
approvals are in-memory, scoped to one tool, and never restored from history.
Application-level extension control is host-installed and opt-in: grants are
opaque, project/model-bound, expiring, and rechecked before dispatch and
delivery; events, model text, and observations cannot install or elevate an
extension, and there is no extension approval surface. The Goal host is trusted
operator-side code, not a hostile-code sandbox. Tool networking is on by
default and can be disabled independently of provider access. Cancellation is
not rollback, and experimental container execution is not an approved isolation
boundary. See [Security](SECURITY.md) and the
[security design](docs/design/06-security.md).

## Project Status

**0.5.2-beta.1.** The scoped M0–M4 gates are complete for their recorded reference
environments. The demand-driven M5 extensibility slice is experimental and
opt-in: host-installed scoped extension control, protocol/SDK fixtures, and the
TypeScript Goal pilot and Python SDK are implemented and locally verified, not
a third-party extension marketplace or isolation guarantee. Production and
security readiness are not claimed.
[Migration status](docs/tasks/08-architecture-migration.md) · [Contributing](CONTRIBUTING.md)

### Vision

Keep the execution core small and give models the evidence they need without
replaying an ever-growing transcript. Context estimation and compaction are
implemented; [Semantic IR and compiler-inspired memory](docs/research/task-context-compiler.md)
remain research.

## License

[MIT](LICENSE) · Copyright (c) 2026 Lam K.
