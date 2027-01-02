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
  <strong>Run agents anywhere.</strong><br />
  From tiny computers to browsers.
</p>

<p align="center">
  <strong><a href="https://nxa.lam.wiki/#demo">Try the Playground</a></strong> ·
  <a href="https://github.com/immane/nxa/releases">Download</a> ·
  <a href="#get-started">Install the CLI</a> ·
  <a href="docs/index.md">Docs</a>
</p>

<p align="center">
  <img src="docs/icons/nxa-floppy.svg" alt="nxa floppy disk labeled 1.44 MB" width="216" /><br />
  <strong>A coding agent that fits on a floppy.</strong><br />
  One 1.37 MiB Mac disk image. Five ways to run.<br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="License: MIT" /></a>
  <a href="docs/tasks/26-final-core-boundary-and-freeze.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.1-orange.svg" alt="Stage: Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <strong>English</strong> · <a href="docs/i18n/README.zh-CN.md">简体中文</a> · <a href="docs/i18n/README.zh-TW.md">繁體中文</a> · <a href="docs/i18n/README.ja.md">日本語</a> · <a href="docs/i18n/README.ko.md">한국어</a> · <a href="docs/i18n/README.de.md">Deutsch</a> · <a href="docs/i18n/README.fr.md">Français</a> · <a href="docs/i18n/README.es.md">Español</a> · <a href="docs/i18n/README.ru.md">Русский</a> · <a href="docs/i18n/README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

Ask nxa to trace a bug, explain a codebase, or make a change and run the
checks. In the terminal, press **Tab** to switch between **Plan** and
**Build**. In the Web client, choose **Read only** to investigate without
edits or commands. The same Rust runtime powers both interfaces and the
desktop apps.

**[v0.7.0-beta.0 is the published Task 26 beta release and GitHub Latest](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0).**
It adds the frozen core and extension boundary, the three local permission
modes (Strict, Development and operator-selected Unrestricted), and the 0.7
beta package matrix; no stable `0.7.0` release is planned. The default
curl/PowerShell installers and Homebrew fetch `v0.7.0-beta.0`; `v0.6.1-beta`
remains the previous release. On macOS and Linux, you can inspect a project,
edit multiple files, run checks, and fix failures without installing Docker,
plugins, or an SDK. Upgrading from v0.6.0-beta keeps your configuration, saved
revision-6 sessions, and plugin grants. See the
[v0.7.0-beta.0 release notes](docs/releases/v0.7.0-beta.0.md).

> **Windows Beta:** Native Windows x64 is still a restricted Beta: TUI and
> Headless sessions are read/list only, and the desktop/Windows Beta Server adds
> bounded search, new-file creation, and fixed-shape MXC PowerShell; it has no
> `host_patch`, overwrite, Skills, Helpers, plugins, background tasks, container,
> peer runtime, or Development/Unrestricted modes. The desktop launcher also
> requires WebView2 and the separately distributed pinned MXC component. Native
> Windows parity with macOS/Linux is a post-freeze platform track and remains
> the full-feature path for in-place NTFS checkouts. The Windows Beta works in
> place on NTFS with the restricted tool set above. For the full feature set
> today, use the macOS/Linux packages; WSL2 can run the Linux x86_64 package for
> repositories kept on the WSL ext4 filesystem, but `/mnt/c` NTFS checkouts are
> not a validated full-feature path.
> See [Windows package details](packaging/windows/README.md).

## See it in action

<p align="center">
  <img src="docs/images/demo.gif" alt="nxa terminal demo" width="45%" /> &nbsp; <img src="docs/images/tui.png" alt="nxa terminal workspace" width="45%" />
  <br />
  <strong>Terminal</strong> — A keyboard-first workspace for coding and reviewing changes.
</p>

<p align="center">
  <img src="docs/images/web.png" alt="nxa embedded web client" width="45%" /> &nbsp; <img src="docs/images/appearance.png" alt="nxa appearance settings" width="45%" />
  <br />
  <strong>Web &amp; desktop</strong> — A visual workspace for projects, conversations, and settings.
</p>

## Try the Playground

**[Open the Playground →](https://nxa.lam.wiki/#demo)** · No installation needed.

A Linux VM boots in your browser tab. The **App**, **Terminal**, **Files**,
**Shell**, and **Preview** share one workspace. In App or Terminal, choose
**Free (Auto)** to start without an API key, then paste this prompt:

> Build a focus timer in `site/index.html` with a 25-minute countdown,
> start, pause, and reset buttons, and a progress ring. Use one HTML file.

Open **Preview** to try the timer, inspect the code in **Files**, then ask
nxa to add a five-minute break. For a server-side example, ask it to save
completed sessions with a [QuickJS `.qjs` endpoint](website/README.md).
Use **Save** in the Playground toolbar to keep a checkpoint in this browser.

The code runs in the browser VM. Model requests go to the selected provider.
[Free (Auto)](QUICKSTART.md#free-auto) sends conversation context, code, and
tool results to Kilo or Vireonix, who may log them or use them for training.

<details>
<summary>Playground architecture · What runs in your browser?</summary>

```mermaid
flowchart TB
    subgraph Browser["Browser tab"]
        Views["App · Terminal · Files · Shell · Preview"]
        Worker["WebVM Worker · v86"]
        Storage[("Local checkpoints<br/>OPFS + IndexedDB")]
        Bridge["Provider bridge"]

        subgraph Linux["Linux guest"]
            Agent["nxa-webvm-agent"]
            NXA["nxa server · TUI + Headless"]
            Shell["Shell"]
            Site["Preview server · QuickJS"]
            Files[("Shared files · /workspace")]

            Agent <--> NXA
            Agent <--> Shell
            Agent <--> Site
            NXA <--> Files
            Shell <--> Files
            Site <--> Files
        end

        Views <-->|"UI requests and terminal I/O"| Worker
        Worker <-->|"Save and restore"| Storage
        Worker <-->|"Virtual console channels"| Agent
        Worker <-->|"Model requests and responses"| Bridge
    end

    Bridge <-->|"HTTPS · streaming"| Provider["Selected model provider"]
```

[Explore the WebVM channels and runtime boundaries](website/README.md#runtime-boundaries)

</details>

## Fast and small

| Measurement | Result |
| --- | --- |
| [Task 26 Full DMG beta verification](docs/tasks/evidence/26m-release.md) | **1,436,998 bytes** — the App, Web client, server, CLI, and TUI fit on a 1.44 MB floppy, 37,562 bytes below the strict gate. Only the Full DMG is size-gated. |
| [Local server, 0.6.0-beta candidate measurement](docs/measurements.md#task-25-combined-macos-builds) | **18.5 ms** median from launch to the first successful health check over seven starts · **7.53 MiB** median idle RSS. No model provider was configured. |
| [Warm terminal startup, M0 reference builds](docs/tasks/04-m0-gates.md) | **12.4 ms** on Linux x86_64 · **32.3 ms** on macOS arm64. Median time to first input response over 30 launches per host, excluding model latency. |
| TUI + Headless after 10 turns in a local Playground VM | **3.35 MiB** proportional set size (PSS) · **7.63 MiB** summed resident set size (RSS). |

<details>
<summary>What the memory numbers include</summary>

We ran nxa v0.5.2-beta.0 in a 128 MiB Linux WebVM in Chrome using Kilo's
`kilo-auto/free` model. After nine short arithmetic prompts and one file-read
task, `/proc/<pid>/smaps_rollup` reported 1,794 KiB PSS for the TUI and
1,634 KiB for its Headless child. That's **230 KiB more** in total than
just after model selection.

PSS divides shared pages among processes. Summing RSS counts shared pages
more than once. These are end-of-run readings for those two processes, not
peak usage or the memory cost of Chrome, the emulator, or the Web server.
Longer histories and larger tools can use more memory.

[More measurements and methodology](docs/measurements.md)

</details>

## Phones and small computers

**Session display.** In Web and App, **Settings → Session → Verbosity** controls
tool calls, commands and thoughts locally. **None** and **Low** show the latest
step throughout a run. When it ends, **None** hides activity and **Low** keeps
each group collapsed with a step count and elapsed time when available.
**Medium** is the default.
**High** expands calls, and **Full** expands thoughts too.

**Phones and tablets.** On narrow screens, the Web client tucks the sidebar
into a drawer and lets you switch projects from the message composer. To
reach nxa running on another machine, you'll need a secure tunnel to that
host. The [local server](#run-the-web-client-locally) listens on loopback only.

**Raspberry Pi.** We've tested nxa on both the **Raspberry Pi Zero W v1.1**
and the **Raspberry Pi 3 B+**. Current releases don't include a Raspberry Pi
binary.

In our [Pi 3 B+ test](docs/measurements.md#raspberry-pi-3-compatibility-probe),
a custom ARMv7 build of v0.3.0-alpha completed an 11-turn run with 13 tool
calls on a board with 927 MiB of RAM. The Pi ran the agent and tools while
a remote provider ran the model. The server used **3.58 MiB RSS at idle**.

On the Pi Zero W, two live sessions built and localized
[Microcosm](https://github.com/immane/microcosm), a WorldBox-inspired
civilization simulation with a dependency-free C++17 engine and a Canvas/Web
client. The [original 201-turn live coding session](docs/measurements.md#raspberry-pi-zero-w-live-coding-session-2026-12-26)
took 6h15m (6h47m session wall time after one manual resume following a
provider timeout), with the TUI near 10.6 MiB RSS and the game service at
4.9 MiB.

<details>
<summary>A second i18n follow-up · Metrics, findings, and demo video</summary>

A second
[i18n follow-up](docs/measurements.md#i18n-follow-up-2026-12-26) added an
English-default, Chinese-switchable UI in 2h32m52s (289 turns, plus a 2m57s
restart follow-up to make it live), bringing the project to ~11.3k lines of
C++ and Web source and ~$1.10 total estimated provider cost at list prices.
The measurements also record swap pressure from on-device compilation,
headless browser checks, and the harness issues these runs surfaced: a 600 s
timeout without automatic retry, a stale live service after the i18n run,
and a fake-DOM smoke test that hung for ~32 minutes.

https://github.com/user-attachments/assets/5bc2164f-d3b6-4c6c-95a8-061459f012ad

<p align="center">
  <sub><strong>Microcosm</strong> — built and localized by nxa on a Raspberry Pi Zero W · <a href="https://github.com/immane/microcosm">source</a> · <a href="https://github.com/immane/microcosm/blob/main/media/microcosm-intro-16x9.mp4">1080p MP4 (48.8 s)</a></sub>
</p>

</details>

## What you can do

- **Review a change.** Search a project, follow a call across files, and run
  checks through the selected permission mode: sandboxed Development (the
  default), Strict, or operator-selected Unrestricted for environments where
  an external VM supplies isolation. Ask nxa to explain the diff before editing.
- **Choose your model.** Use Free, connect a provider such as DeepSeek,
  OpenAI, Anthropic, or OpenRouter, or run [Ollama locally](QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end).
- **Keep working during a run.** In Web and desktop, queue a follow-up,
  steer the next turn, or ask a separate `/btw` question. On supported local
  projects, Helpers can explore in parallel or edit separate files.
- **Check a background command.** In a new local development session on
  macOS or Linux, use `/tasks` in Web or the packaged TUI to read recent
  output or stop a command. The v0.6.1-beta line fixed a bug that could drop
  bytes when several commands produced output at once.
- **Pick up where you left off.** On macOS, close a conversation in the App
  and continue in the TUI. On Windows, desktop, TUI, Headless and CLI sessions
  share a private revision-6 checkout store. Restoring a session never replays
  tool calls.
- **Connect an application or independent client.** The [Python, Rust, and TypeScript SDKs](extensions/README.md)
  use scoped grants, observations and receipts without receiving the operator
  bearer or approval channel; the Task 26 peer-v2 contract and reference host
  remain experimental until the Task 27 production host. See [Extensions](#extensions).
- **Automate a task.** Send a [tool-free prompt](QUICKSTART.md#run-one-prompt-from-the-command-line)
  with `nxa run "Explain HTTP 429"`, or drive a Headless session from
  [Python](extensions/sdk/python/README.md), [Rust](extensions/sdk/rust/README.md),
  or [TypeScript](extensions/sdk/typescript/README.md).

## Get started

**Upgrading?** Read the [v0.7.0-beta.0 release notes](docs/releases/v0.7.0-beta.0.md)
(current GitHub Latest) and the [v0.6.1-beta notes](docs/releases/v0.6.1-beta.md)
for the previous release. Existing revision-6 sessions, configuration and
plugin grants remain compatible from v0.6.0-beta; old, mixed or
`.migration.json`-marked session stores are refused without modification:
[back up the old store and start fresh](docs/contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion).
The current store does not import or convert old snapshots, and refusal leaves
the old files untouched. The 0.7 line remains a beta release; its extraction,
compatibility and migration records are in the
[26M release record](docs/tasks/evidence/26m-release.md) and
[capability matrix](docs/tasks/evidence/26m-capability-matrix.md).

**Terminal · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

The installers fetch the GitHub Latest terminal assets (currently
`v0.7.0-beta.0`) and verify their SHA-256 checksums. On macOS and Linux, the
installer puts `nxa` in `~/.local/bin`. Before starting the TUI, register your
project folder in the server's project catalog or
[map the default workspace in `tui.json`](QUICKSTART.md#tui-shared-and-local-saved-sessions).
The TUI needs this mapping to open shared history.

Run `nxa` in your project, choose **Free (Auto)** or connect a provider,
then try: *“Trace how this project starts and show me where to add a test.”*
Use `:connect` or `/connect` to add a provider and `:model` to switch models.
`nxa sessions list` shows saved sessions (on Windows use
`.\nxa-cli.exe sessions list --project <checkout> --json`). On Windows the
TUI and desktop use the private revision-6 checkout store; old, mixed or
unsupported snapshot layouts are refused without modification and can be
backed up and reset.

[Installer details and beta fallback](QUICKSTART.md#install-the-terminal) ·
[Build from source](QUICKSTART.md#start-from-source)

### Packages and manual downloads

The `0.7` beta package matrix separates the full desktop App, the
server+web+tui terminal/browser package, and the minimal CLI/headless/Server
API package. Only the macOS Full DMG is subject to the strict
`< 1,474,560`-byte floppy gate; minimal and server+web+tui are measured without
it. The `0.7.0-beta.0` artifacts are published on the
[release page](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0) and
the Homebrew formulae are published in `immane/tap`; `v0.7.0-beta.0` is
GitHub Latest and no stable `0.7.0` release is planned.

| Platform | Package | Contents | Start |
| --- | --- | --- | --- |
| macOS, Apple Silicon | **Full** `.dmg` | App, embedded Web, Server, TUI, CLI and Headless | Drag `nxa.app` to Applications. For the terminal, run `/Applications/nxa.app/Contents/Resources/nxa tui`. |
| macOS, Apple Silicon | **server+web+tui** `.tar.gz` / Homebrew `nxa` | CLI, Headless, Server, embedded Web and TUI; no desktop App | Extract and run `python3 install.py "$HOME/.local/bin"`. From the [tap](https://github.com/immane/homebrew-tap): `brew install immane/tap/nxa`. |
| macOS, Apple Silicon | **minimal** `.tar.gz` / Homebrew `nxa-runtime` | CLI, `headless --stdio` and Server API; TUI/Web/App disabled | Extract and run `python3 install.py "$HOME/.local/bin"`. From the [tap](https://github.com/immane/homebrew-tap): `brew install immane/tap/nxa-runtime`. |
| Linux, x86_64 | **minimal** / **server+web+tui** `.tar.gz` | Same minimal and server+web+tui split without the desktop App | Extract and run `python3 install.py "$HOME/.local/bin"`; start `nxa` for the terminal or Server. |
| Windows 11, x64 | **minimal** `.tar.gz` | CLI, Headless and Server API (`nxa-cli.exe`) | Extract and run `.\nxa-cli.exe` for CLI/Headless/Server; TUI/Web/App are disabled. |
| Windows 11, x64 | **Full** `.zip` | Desktop App (`nxa.exe`) and console/backend (`nxa-cli.exe`) with WebView2/MXC | Extract the ZIP and run `.\nxa-cli.exe tui`, or open `nxa.exe` for the desktop beta. |
| i686 WebVM | `nxa-i686-linux-musl` | Browser guest binary; unchanged by Task 26 | Used by the [Playground](#try-the-playground); no native install. |

Homebrew formulae `nxa` and `nxa-runtime` both install the executable `nxa`
and declare a conflict, so install only one. The Windows beta desktop launcher
requires WebView2 and the separately published pinned
[MXC component](packaging/windows/README.md) (`mxc-component-v1.1.0`); the
terminal runs without MXC. macOS beta packages are ad-hoc signed: Homebrew and
`curl` downloads are not quarantined and run without Gatekeeper prompts, while
a browser-downloaded DMG or `.tar.gz` is quarantined and may require explicit
Open Anyway; Developer ID signing and notarization remain future stable-release
work.

### Run the Web client locally

Run `nxa server` (`.\nxa-cli.exe server` in the Windows ZIP) and open
[http://127.0.0.1:8471/](http://127.0.0.1:8471/) to explore the interface.
The server includes the Web client. By default, workspace tools and the
project catalog are off (`--tools none`); the removed `--tools fake` is
rejected with guidance to use `--tools none`. On macOS and Linux, with
`--tools real`, local tools default to Development and accept
`--permission-mode strict|development|unrestricted`; only the operator may
select Unrestricted, and a missing sandbox never falls back from Strict or
Development to native execution. On Linux and macOS, a standalone `nxa server`
started with `--tools real` and its required authentication token creates or
reuses `~/nxa-workspace` as its default workspace when no tools root is
selected, instead of the current directory. An explicit `--tools-root`
overrides `defaults.launch.tools_root`, and an unavailable explicit root fails
startup without fallback; callers that need the current directory must pass
`--tools-root "$PWD"`. TUI/Headless, WebVM, container explicit authorization,
and standalone Windows Beta keep their existing constraints; the desktop app
reuses its selected startup directory. This default-workspace behavior is part
of the published `0.7.0-beta.0` beta.

To chat, including with **Free (Auto)**, set `NXA_SERVER_TOKEN` to a random
64-character hexadecimal token. Start `nxa server --auth-token-env NXA_SERVER_TOKEN`
and enter the same token in **Settings**.
This authenticates your browser to the local server, not to the model provider.
With a configured model, the client opens the real workspace directly; with no
configured model it opens Provider setup while consent-gated Free (Auto) remains
available, and it never starts a simulated conversation.
See [Web setup](docs/design/14-web-client.md) for project tools and permissions.

## Architecture

The packaged terminal talks to a private Headless child over stdio. The browser and
desktop apps use the loopback HTTP/SSE server. Both paths use `nxa-bootstrap`
to assemble the same runtime, which owns execution, admission, permissions,
human approval, credentials, workspace isolation, budgets, cancellation and
durable consistency. It sees an authenticated peer and scoped requests, not a
registry of extensions; external peers never receive the operator bearer,
human approval channel or an unrestricted private pipe.
[How the transports share one engine](docs/tasks/17-shared-engine-bootstrap.md) ·
[Task 26 extension boundary](docs/tasks/26-final-core-boundary-and-freeze.md)

```mermaid
flowchart TB
    TUI["TUI<br/>Terminal presentation"]
    Web["Web / desktop app<br/>Browser or system webview"]
    CLI["CLI / one-shot"]

    subgraph Transports["Transport adapters"]
        Headless["Headless stdio adapter<br/>Private pipes + nxa-wire frames"]
        Server["Server HTTP/SSE adapter<br/>Loopback, auth, static Web assets"]
    end

    Bootstrap["nxa-bootstrap<br/>Config, credentials, tools, policy, store"]
    Core["Domain core<br/>Types, transitions, contracts"]
    Runtime["Agent runtime<br/>Admission, runs, budgets, cancellation"]
    Modes["Execution policy<br/>Development sandbox · Strict approvals<br/>Operator-only Unrestricted (external VM)"]
    Context["Context engine: nxa-context<br/>Estimation, safe reduction, memory projection"]
    Provider["Provider adapters<br/>Protocol and direct/relay routing"]
    Tools["Tool execution adapters"]
    Container["Container environment crate<br/>Explicit feature build<br/>omitted from 0.7 beta default packages"]
    Store["nxa-session<br/>TUI default; server opt-in"]
    Builtin["Built-in Rust coding tools"]
    Bridge["Command plugin adapter<br/>Manifest + sandboxed runtime"]
    Plugins["User-installed local commands<br/>checks, LSP, MCP bridge"]
    Client["SDKs / independent clients / reference peer<br/>Python · Rust · TypeScript · test host"]
    Boundary["nxa-extensions boundary<br/>Scoped grants, observations, callbacks, receipts<br/>no bearer, approval channel or unrestricted pipe"]

    TUI <-->|Commands / events| Headless
    CLI -->|one-shot| Bootstrap
    TUI -. "in-process development backend" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|Session assembly| Runtime
    Bootstrap -. "explicit container composition" .-> Container
    Bootstrap -->|"Opens selected store"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime --> Modes
    Modes --> Tools
    Runtime <-->|Provider port| Provider
    Runtime <-->|"Tool port + dispatch/delivery checks"| Tools
    Container -. "File and command executors" .-> Tools
    Runtime <-->|Store port| Store
    Tools -->|Direct calls| Builtin
    Tools --> Bridge
    Bridge -->|"Bounded argv or stdin"| Plugins
    Client -. "private stdio child + SDK" .-> Headless
    Client -. "scoped HTTP/SSE (opt-in)" .-> Server
    Client -. "peer-v2 Unix transport check" .-> Boundary
    Server -. "host-installed adapter<br/>disabled by default" .-> Boundary
    Boundary -. "scoped host operations<br/>rechecked at dispatch/delivery" .-> Runtime
```

<details>
<summary>Container topology</summary>

Local execution is the default. Default `0.7` beta packages omit the Container
feature; explicit source builds can still enable `container`, and its supported
distribution is planned for restoration under Task 29. The diagram shows this
integrated explicit-build path. An
[experimental companion](extensions/apps/container/README.md#local-container-backend-companion)
requires a matching host build and an explicit backend path. If that backend
is unavailable, nxa stops rather than running the command locally.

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
    participant Peer as Optional peer / extension
    participant Store as Session store

    UI->>Runtime: Submit task
    Runtime->>Runtime: Resolve effective permission mode and profile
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
                Runtime->>Runtime: Validate mode, scope, authority and dispatch
                opt External decision provider configured
                    Runtime-->>Peer: Scoped request or observation
                    Peer-->>Runtime: Typed reply, denial or refusal
                end
                opt Approval required
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: Approve the exact call
                end
                opt Persistent side-effecting call
                    Runtime->>Store: Record operation intent
                    Store-->>Runtime: Durability acknowledged
                end
                Runtime->>Runtime: Recheck authority at delivery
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

- **Add tools to nxa.** Import a local command manifest in **Settings → Plugins**
  on Web or desktop. [Optional plugins](plugins/README.md) add Git review,
  project checks, documentation lookup, LSP navigation, and a bridge to
  selected stdio MCP tools. Each call stays under the effective permission
  mode and exact-call approval policy. [Plugin guide](docs/design/04-tool-plugins.md)
- **Build an application around nxa.** The [Python, Rust, and TypeScript SDKs](extensions/README.md)
  use the shared [protocol](extensions/protocol/) for private Headless child
  sessions and opt-in [scoped HTTP/SSE control](docs/contracts/07-extension-control.md).
  A trusted host applies scoped grants, observations, callbacks and receipts;
  it retains the operator bearer, credentials, permissions and human approval
  channel. Task 26 adds the peer-v2 negotiation contract
  ([contract](docs/contracts/08-peer-negotiation.md),
  [schema](extensions/protocol/peer-v2.schema.json)) and an experimental Unix
  transport check (`nxa headless --peer-stdio` / `nxa server --peer-runtime`)
  exercised by the minimal out-of-process
  [reference host](extensions/reference-host/README.md). It is a test host,
  not the Task 27 production host. The core sees authenticated scoped peers,
  not an extension registry, and never exposes an unrestricted private pipe.
- **Try a standalone app.** [Goal](extensions/apps/goal/README.md) asks a
  model to select tests and verifies that the selection covers your labels.
  It does not run the tests. Install or roll back the experimental
  [Goal 1.0.0 package](extensions/apps/goal/README.md#independent-local-distribution-experimental)
  independently of nxa. It requires Node.js 22.18.0 or later on macOS or Linux.

Application-level extension control remains experimental and opt-in. Default
`0.7` beta packages omit Container and ship no production Extension Host;
[Task 27](docs/tasks/27-external-extension-host-and-ecosystem.md) provides the
production host and packages, and
[Task 29](docs/tasks/29-external-feature-parity.md) restores externalized
first-party features.

## Safety and Trust

The server binds to loopback. Configured providers and real tools require
authentication. Local commands follow the selected permission mode:
Development uses the mandatory OS sandbox (`sandbox-exec` on macOS, `bwrap` on
Linux) and asks before out-of-scope file access; Strict adds per-call
confirmation for mutations and commands; Unrestricted is operator-only native
execution for environments where an external VM supplies isolation. Missing
sandbox support or an unavailable mode fails closed and never downgrades a
constrained mode to Unrestricted. Tool networking is on by default and can be
disabled independently of provider access. Cancellation does not undo changes.
External peers and extensions are authenticated, scoped and opt-in; they never
receive the operator bearer, approval channel or unrestricted private pipe.
Default `0.7` beta packages omit Container; explicit Container builds remain
experimental. [Security](SECURITY.md) ·
[Security design](docs/design/06-security.md)

## Project Status

**v0.7.0-beta.0 published (Task 26 beta, GitHub Latest).** Task 26 is complete
through 26M; the `0.7` line remains a beta release and no stable `0.7.0`
release is planned. The line freezes the local permission model (Strict,
Development and operator-selected Unrestricted), the core/extension boundary
and peer-v2 contract with a reference host, and the 0.7 beta package matrix
(macOS Full DMG plus minimal/server+web+tui packages with Homebrew formulae at
`immane/tap`, Linux minimal/server+web+tui `.tar.gz`, Windows minimal
`.tar.gz` plus Full portable ZIP, and unchanged i686 WebVM; Container omitted
from default packages until Task 29). GitHub Latest is `v0.7.0-beta.0`, so the
default installers and Homebrew fetch it; `v0.6.1-beta` remains the previous
release. Application-level extension control
remains experimental and opt-in; production host and first-party packages
belong to Tasks 27+, with Windows parity handed off to Task 26W. See
[Task 26 status](docs/tasks/26-final-core-boundary-and-freeze.md),
[26M release record](docs/tasks/evidence/26m-release.md),
[capability matrix](docs/tasks/evidence/26m-capability-matrix.md),
[latest published release notes](docs/releases/v0.7.0-beta.0.md), and
[contributing guide](CONTRIBUTING.md).

### Tests and evidence

[Testing guide](docs/testing.md) · [Performance measurements](docs/measurements.md) ·
[SWE-bench run history](docs/research/agent-benchmarks.md) ·
[16K context experiment](docs/tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)

### Vision

Keep the execution core small and give models the evidence they need without
replaying an ever-growing transcript. Context estimation and compaction are
implemented; [Semantic IR and compiler-inspired memory](docs/research/task-context-compiler.md)
remain research.

## License

[MIT](LICENSE) · Copyright (c) 2026 Lam K.
