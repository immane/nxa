# Browser Linux demo: implementation plan

Status: **P0–P2 passed on 2026-12-20; P3 in progress (Provider Bridge
transport, controlled guest-port proxy and a live zero-key Kilo browser
completion/tool path verified; keyed provider matrix and browser-memory user
keys remain); P4 checkpoint generations passed in headless Chromium; P5
Next.js/Tailwind migration and Chromium preview passed (Firefox/Safari,
Vercel preview deployment and cross-device measurements remain).** A real
i686 Linux guest runs under QEMU and v86 in headless Chromium; the P1 image
has a private virtio-console installer and Bubblewrap 0.13.1 profile A
verified; P2 adds persistent TUI/Shell PTYs and an authenticated loopback Web
proxy on private virtio-console channels, with real model-driven
`host_exec`/`host_read` and stream cancellation verified using a deterministic
fixture; P3 groundwork adds allowlisted loopback guest-port HTTP/SSE
forwarding, a Worker/MessageChannel VM transport, an isolated sandboxed
preview shell, build-generated provider origins and the Kilo zero-key Free
route; P4 adds browser-local checkpoint generations, workspace export/recovery
and single-writer locking; P5 migrates the landing site to Next.js + Tailwind,
integrates xterm/WebVM views and adds production-like headers/locale checks
in Chromium. Evidence is in
[webvm-p0.json](../tasks/evidence/webvm-p0.json),
[webvm-p1.json](../tasks/evidence/webvm-p1.json),
[webvm-p2.json](../tasks/evidence/webvm-p2.json),
[webvm-guest-port-proxy.json](../tasks/evidence/webvm-guest-port-proxy.json),
[webvm-p3-provider-bridge.json](../tasks/evidence/webvm-p3-provider-bridge.json),
[webvm-p3-kilo-free-router.json](../tasks/evidence/webvm-p3-kilo-free-router.json),
[webvm-p4-checkpoint.json](../tasks/evidence/webvm-p4-checkpoint.json),
[webvm-p5-next-site.json](../tasks/evidence/webvm-p5-next-site.json)
and [webvm-progress.md](../tasks/webvm-progress.md). Keyed live provider
compatibility, Firefox/Safari/mobile measurements and production deployment
are still unverified. No sandbox exception is established by this document.
The WebVM Playground is an independent browser demonstration: it is not part of
native macOS, Windows or Linux production packages, and removing simulated
tools and providers from those packages does not remove the Playground's guest
server, fixtures or provider bridge. Its guest server remains a real-workspace
server scoped to `/workspace`; standalone WebVM smoke launches that only check
health and the embedded Web shell use `--tools none`.

## 1. User experience and release criteria

Opening the website starts a real Linux guest on the visitor's device. On a
first visit it installs nxa automatically; on a return visit it resumes the
last compatible checkpoint. No extension, companion process, account, manual
boot command, or network configuration is required to reach the demo.
Booting does not submit a prompt or spend a user's API credits.

Keep the current visual identity, language selector, download and documentation
links. Replace the recorded demo and repeated marketing sections with one
resizable workspace. Keep the install command below it. Provide three views:

| View | What must actually run |
| --- | --- |
| Terminal (default) | Interactive nxa TUI in a guest PTY |
| Web | The repository's Web client talking to the guest nxa server |
| Shell | A separate guest PTY with a shell, `vi`, and the installed `nxa` CLI |

Switching views must not reboot, reinstall, or terminate a running command.
Show boot progress, network capability, last successful save, Save, Reset,
and fullscreen. Keep diagnostic details behind the status indicator.
Confirm Reset before deleting local work. Leave the website and downloads
usable when the VM cannot start.

The target is parity with the Linux product. **Direct browser networking
alone cannot deliver unrestricted Linux networking.** Track a usable
browser-only demo and full network parity as separate milestones. Do not
claim full parity while a required tool, protocol, or provider is missing.
Do not require a local helper to close the gap.

## 2. Baseline and ownership

| Existing boundary | Planned change |
| --- | --- |
| [Static site](../../website/README.md), [Pages workflow](../../.github/workflows/pages.yml) | Migrate `website/` to Next.js and Tailwind CSS on Vercel. Keep the VM client-side. |
| [CLI package](../../crates/nxa-cli/Cargo.toml), [workspace profiles](../../Cargo.toml) | Build a separate i686 artifact from the same entry point and runtime. Start with `release-linux-package`. |
| [Command executor](../../crates/nxa-tools/src/exec.rs), [network policy](16-tool-network-access.md) | Measure normal `bwrap` first. Consider a guest-specific execution backend only under section 5. |
| [Providers](../../crates/nxa-config/src/presets.rs), [transport](../../crates/nxa-openai/src/provider.rs) | Introduce a browser transport below provider logic. Linux currently uses an external OpenSSL process for HTTPS. |
| [Web client](14-web-client.md), [response policy](../../crates/nxa-server/src/web.rs) | Reuse the actual client and authenticated API; preserve native framing and origin protections. |
| [Testing](../testing.md), [security](06-security.md) | Keep native regression gates, add browser-specific evidence and negative tests. |

Proposed file ownership, to be created only as the respective work lands:

```text
website/app/                 page, localized copy, metadata
website/components/demo/     terminal, Web view, lifecycle controls
website/lib/vm/              worker, guest channels, artifact loader
website/lib/bridge/          direct, offline, optional relay contract
website/lib/storage/         checkpoint generations and recovery
packaging/webvm/             kernel/rootfs configs, init, guest helpers
scripts/webvm/               reproducible build, manifest and smoke checks
dist/webvm/                  generated versioned assets, not tracked source
```

```text
Vercel: static site + versioned assets (or a separate asset CDN)
                         |
Browser UI ---- typed messages ---- VM worker ---- v86 candidate
  |                                   |              |
  |                                   |          i686 Linux
  |                                   |          init + PTYs + vi
  |                                   |          nxa TUI / CLI / server
  |                                   |
  +-- trusted Web client <--- local API channel ---> guest loopback
                                      |
                          +-----------+------------+
                     local checkpoints       outbound broker
                                            /       |       \
                                        Direct   Offline   Relay (optional)
```

The page owns presentation and navigation. One worker owns the VM, its
devices, and channel lifetimes. The browser broker owns outbound permissions;
the guest cannot change them. Vercel serves downloads, not inference, VM
execution, snapshots, or a default traffic proxy.

## 3. Prove compatibility before migrating the site

1. Pin a [v86](https://github.com/copy/v86) revision for the spike. Its
   documented lack of x86-64 support rules out the existing Linux x86-64
   archive. Boot an i686 kernel with serial console and run a small PTY test.
2. On a Linux builder, use the workspace stable toolchain and locked
   dependencies. Try `i686-unknown-linux-musl` with a matching linker and
   sysroot; verify the ELF architecture, interpreter and dynamic dependencies.
   If blocked, repeat with `i686-unknown-linux-gnu` and include the loader and
   libraries in the size measurement. Record actual compiler and linker versions.
3. Build the complete `nxa-cli` binary before optimizing. Audit platform
   bindings, pointer-sized conversions, large file offsets, time values,
   atomics, terminal layouts and CPU instruction requirements. Test file I/O,
   threads, signals, process cleanup, local sockets and entropy **in the VM**.
   A cross-compile or a native Linux test alone does not pass this gate.
4. Start CLI, TUI and server with deterministic test data. Exercise one
   complete streamed tool round trip. Measure boot-to-input, key echo,
   resident guest memory, browser peak memory and compressed bytes on a named
   device/browser. Compare a minimal and a `bwrap`-capable image.
5. If neither target works, publish the exact failing boundary before
   selecting another browser emulator. Moving execution to a cloud VM would
   change the product requirement and is not an automatic fallback.

## 4. Image, installation and startup

Use a pinned Buildroot configuration as the first candidate. Keep only the
emulated hardware drivers in use, console, PTYs/devpts, procfs, sysfs,
tmpfs, loopback, required filesystems, clock and entropy support. Include
BusyBox `sh`, `vi`, basic file/text/archive tools, an init supervisor and
the guest channel helper. Include network drivers, namespaces, certificates
and TLS tools according to the tested execution/network profile. Do not
remove kernel features based on compressed size alone.

**Proposed size gate:** aim for 5 MB, reject above 10,000,000 bytes for
`bzImage` plus compressed rootfs and any other mandatory Linux boot payload.
Count embedded initramfs once. Report emulator, firmware, nxa, Web assets,
optional tools, total cold download and checkpoint size separately. Do not
move mandatory OS files into an unlabeled second download to pass the gate.
The 10 MB limit applies to the base Linux image, not the entire page, unless
the product budget is revised.

Generate an immutable manifest with build ID, target, nxa revision, image
profile, emulator/firmware revisions, device layout, RAM, protocol and
snapshot versions, file URLs, byte lengths and SHA-256 digests. Pin the
manifest digest in the deployed site. Publish assets before referencing them.
Ship license notices and corresponding source/configuration for redistributed
components as required.

Cold boot:

1. Acquire single-writer ownership for this browser profile. Check storage,
   VM support and the committed checkpoint before downloading a fresh image.
2. Verify bounded asset downloads against the manifest. Fetch the guest
   package in parallel with boot. Never execute a remote shell installer.
3. Guest init mounts filesystems, prepares `/workspace`, creates unprivileged
   identities, sets the terminal locale and starts the control channel.
   Wait for a versioned ready handshake, not a timed sequence of keystrokes.
4. Transfer the verified package through the private installer channel.
   Stage to a temporary file, validate the build ID, atomically install
   `nxa`, then close privileged installation access before accepting commands.
   A failed transfer leaves the prior installation intact.
5. Start the authenticated loopback server, TUI and shell. Mark each view
   ready independently after a health check or first usable terminal frame.
   Save a clean initial checkpoint if storage is available.

Warm boot restores the matching machine first. Rebind channels, refresh
time and entropy, reconnect clients and check health. Never reinstall over a
resumed process. An incompatible update follows section 8.

### Planned i686 distribution profiles

[Task 36](../tasks/27-external-extension-host-and-ecosystem.md#distribution-profiles)
will compose WebVM images from the same pinned `i686-unknown-linux-musl`
NXA binary for a given release and execution variant. Select compatible
system packages, plugins and extensions at image build time. The browser
provider bridge, guest channel helper, boot prerequisites and isolation
requirements stay part of the platform baseline. Section 5's execution
profiles are independent of these package selections.

| Proposed image | Selected components |
| --- | --- |
| `webvm-minimal` | Standalone NXA, Web and TUI with the required guest tools. No Extension Host. |
| `webvm-playground` | Minimal plus the host, Helpers, `/btw` and code checkpoints. Git is optional. |
| `webvm-developer` | Playground plus Git and Memory. Include LSP only with a compatible language server and sufficient resources. |

These are candidate selections, not currently published images. Omit Docker
from all three. Check each native helper and its dependencies for the guest
ABI. Reject an unsupported selection before publishing rather than shipping
a broken command. Include the resolved profile digest in the boot manifest
and checkpoint identity. Changing the extension set requires repackaging,
not rebuilding the core.

Boot Minimal and at least one host-enabled image in v86. Verify the same
core digest, shell and agent startup, expected tool availability, extension
activation, denied access and checkpoint recovery. Reject incompatible
resumes without losing the workspace. Report base Linux bytes under the
section 4 budget, all additional mandatory downloads per profile, total
cold download, ready time, guest memory and checkpoint size.

**Optional later work:** browser-assisted installation after boot is separate
from image composition. Use an explicit user action, a verified compatible
package and an unprivileged host-managed store. Do not reopen the privileged
boot installer or widen the provider bridge. Require bounded downloads,
rollback and checkpoint compatibility tests before enabling this path.

## 5. Command isolation and the 32-bit build

32-bit compatibility and sandbox policy are independent. The current
[Linux contract](../../QUICKSTART.md) requires `bwrap` for `host_exec`;
missing sandbox support must not silently enable direct execution.

**Profile A — preferred:** package `bwrap` and required namespace/mount
support. Test real execution as the guest user, read-only paths, writable
workspace, private temp, process teardown, and `--network disabled`.
Keep this profile if it fits and works.

**Profile B — proposed WebVM-only alternative:** if A fails, record the
failure and size delta. Build a distinctly labeled `nxa-webvm` artifact
using an explicit guest build selection, restricted to the intended Linux
i686 packaging target. Install it as `nxa` only inside the guest. Do not
select it merely because the CPU is 32-bit, a program is missing, or an
environment variable is set. Keep it out of native release archives and
install scripts. Test feature unification so unrelated builds cannot select
the relaxed backend.

The VM isolates the visitor's computer; it does not isolate a model-launched
command from other guest processes. Before enabling real commands without
`bwrap`:

- Keep runtime approvals, argv-only dispatch, cleared environment, bounded
  output, deadlines, cancellation and process-tree cleanup. Run tools without
  root or access to privileged control channels.
- Separate tool and service identities. Keep system files read-only and
  expose only intended writable roots. Test attempted access to credentials,
  server tokens, other processes, installer endpoints and protected paths.
  Application path checks alone cannot confine arbitrary subprocesses.
- Enforce tool networking separately from provider networking. If offline
  isolation cannot be enforced, reject that execution request. Do not label
  the entire guest offline while a tool can still reach the broker.
- Do not mount visitor files, expose browser storage APIs to the guest, or
  forward arbitrary host-local requests. Treat the interactive shell as an
  untrusted guest process too.

If equivalent controls cannot be demonstrated, keep the shell available
but report `host_exec` as unavailable. A weaker execution contract requires
an explicit documented decision before release; it is not a native fallback.

## 6. Terminal and Web integration

Use independent PTYs for TUI and Shell. A bounded byte channel carries
input/output, resize, focus and exit events. Evaluate xterm.js for rendering.
Test UTF-8, CJK widths, IME, paste, Ctrl-C, cursor keys, alternate screen,
`vi` save/quit and resize. Preserve PTYs across view switches and reconnect
the renderer without injecting input. Disable guest-driven clipboard writes
and untrusted navigation by default.

The native server sends `X-Frame-Options: DENY` and `frame-ancestors 'none'`.
An iframe pointing at guest `127.0.0.1` would also address the visitor's
machine. Instead:

1. Package the trusted [Web assets](../../crates/nxa-server/web/) from the
   same revision in a dedicated demo shell. Isolate its styles and storage
   from the marketing page. If framed, serve that shell from a dedicated
   origin restricted to the intended parent, not by weakening native headers.
2. Factor the client's API requests, SSE and project-image loads behind one
   transport. Keep native same-origin behavior. The demo adapter uses a
   private message channel to a guest helper that talks only to the configured
   loopback nxa server. Validate sender, channel generation, route, method,
   size and response type. Never execute guest-supplied HTML or scripts.
3. Preserve server authentication and origin checks. Keep per-boot authority
   out of URLs and logs. Stream status, headers and chunks with cancellation
   and backpressure. Reconcile interrupted runs through the existing snapshot
   API; never resubmit a prompt just because a view reconnected.
4. Share the guest workspace and installed binary. Treat live TUI and Web
   sessions as independent until concurrent session ownership is verified.
   Test file visibility and conflicting writes. Do not promise automatic
   transfer of an in-flight conversation between frontends.

### Guest-port proxy and isolated preview

The hvc3 Web channel accepts an optional BE16 guest port on OPEN. Explicit
ports come only from the root-owned `/etc/nxa-webvm/guest-ports` allowlist
(baked into the image and manifest; the current preview image admits `3000`,
`4173`, `5173`, `8000`, `8080`, `8888`), always target `127.0.0.1:<port>`,
allow only `GET`/`HEAD`/`POST`, and bound request (64 KiB), response (1 MiB)
and concurrency (4 guest streams). The managed nxa target keeps hidden
per-boot bearer injection and origin checks; allowlisted ports preserve caller
authentication and never receive the nxa bearer. v86, package verification,
the private installer and channel clients run in a module Worker behind a
generation-bound MessageChannel RPC that independently validates ports,
methods, routes, headers, sizes and concurrency. The website Browser tab
renders guest HTML/JS only inside an opaque-origin sandboxed iframe
(`sandbox="allow-scripts"` plus a restrictive inline CSP) after the parent
fetches and inlines same-port static resources through the VM client; dynamic
requests use a token-checked postMessage bridge, never host-origin network
access. Responses carrying `X-Frame-Options` or CSP `frame-ancestors` are
refused rather than weakened, and guest HTML is never executed in the
marketing page; native nxa headers remain untouched. The standalone
`website/demo` preview shell and `website/lib/vm/sandbox.js` carry the earlier
P3 isolated renderer. BusyBox `httpd` serves `/workspace/site` on port 8000,
and the baked `/workspace/AGENTS.md` is automatically loaded into session
instructions by the nxa runtime so guest agents know the environment limits.
The website build patches the copied nxa Web shell's `app.js` to route
confirmations through the host modal hook. That patch and its test rely on
source anchors; missing anchors fail the website build. The iframe requests
the built-in Matrix theme via `defaultTheme=matrix` as its fallback when no
valid theme preference is saved.

### Workspace Files panel

The P5 site adds a Files view backed by the existing hvc3 NXW1 workspace tar
stream rather than a guest rebuild. The browser exports the whole `/workspace`
archive through `exportWorkspace()` (16 MiB cap), parses it client-side into a
tree, and presents UTF-8 text files in CodeMirror 6 (512 KiB edit limit),
sanitized Markdown preview and read-only image, audio and video previews. New
files and folders, multi-file imports and folder drops build a tar overlay and
call `importWorkspace()`; overwrite and discard confirmations use the in-page
dialogs. Saving one file uploads only that file in an overlay archive, then
re-exports the workspace and notifies the Browser preview to reload. The Files
view works when checkpoint storage is read-only, but changes still require a
writable tab to enter a checkpoint.

Current snapshot limits:

- Every save and refresh round-trips the complete workspace archive, so cost
  scales with total workspace size rather than the edited file.
- There is no version check against concurrent TUI, Shell or agent writes;
  saving overwrites the current guest path (last writer wins).
- Text saves default to mode `0644` instead of preserving the exported mode,
  so executable scripts can lose their execute bit.
- Reloads are not guarded by request generations; a late refresh can replace
  a newer local draft.
- File save writes the guest filesystem only; the top-level Save action is
  still required to persist a checkpoint and does not flush the editor draft.
- Deletion, renaming, moving and access outside `/workspace` are unsupported.

Proposed follow-up (not implemented): first harden the snapshot path with
request-generation guards, save-time conflict detection, preserved file modes,
incremental local cache updates and explicit draft/checkpoint coordination.
Then add a bounded guest FS protocol over the existing authenticated VM channel
(`list`, `stat`, `read`, versioned atomic `write`, `mkdir`, `rename`, `remove`,
and later change notification). Keep tar export/import for whole-workspace
download, bulk import and checkpoint recovery.

## 7. Network bridge: implement the boundary first

The first deliverable is a browser-side interface, Direct and Offline
implementations, and a fake relay for contract tests. No public relay,
Vercel proxy, local daemon or automatic third-party fallback is required.

| Mode | Capabilities | Limits |
| --- | --- | --- |
| Direct (default) | Browser HTTPS requests to admitted destinations, streamed responses | CORS and browser policy apply; not an arbitrary TLS socket |
| Offline | Guest-local tools and Web API, cached artifacts | Reject external requests explicitly |
| Relay (reserved) | Negotiated guest TCP, UDP and DNS if a compatible service is deployed | No capabilities advertised until tested; consumes relay resources |

**Contract.** Negotiate version, generation and capabilities at startup.
Separate HTTP requests from byte streams and datagrams. Each operation has
an ID, destination, purpose, deadline and size budget. Define open, headers,
data, credit, half-close, cancel, error and close messages; preserve datagram
boundaries. Bound outstanding requests, frame sizes and queued bytes. Reject
unknown versions, stale IDs and out-of-order transitions. Expose aggregate
bytes, latency and error classes without bodies, keys or full URLs.

**Direct path.** Keep provider selection, request encoding, SSE parsing,
tool calls, usage accounting and retry rules in Rust. Pass structured HTTP
requests to the browser before native TLS starts. Return status, selected
headers and streamed bytes. Do not intercept encrypted guest traffic or
pretend that [v86's fetch backend](https://github.com/copy/v86/blob/master/docs/networking.md)
can transparently run native HTTPS, Git or SSH. Cover model discovery as
well as inference. Inventory other HTTP consumers separately.

**WebVM Provider Bridge implementation.** After the installer exits, hvc0 is
reused as a private NXB1 frame channel between a guest bridge agent and the
browser Worker. The agent exposes a root-managed Unix socket
(`/run/nxa-webvm/provider.sock`, owned by `nxa`) and relays framed metadata,
request body, response headers/body and cancellation; it does not parse
provider traffic. Rust provider transport is opt-in through
`NXA_WEBVM_PROVIDER_SOCKET`, transmits only structured HTTPS
method/URL/header/body frames and reconstructs HTTP response bytes for the
existing parser, so provider selection, encoding, SSE, tool calls, usage and
retry rules remain in Rust. The browser Worker routes admitted origins through
the existing Direct/Offline bridge; validation, redirect refusal, credential
handling and response bounds stay there. Uncertain browser fetch failures map
to terminal provider errors so a POST is never silently replayed. Native nxa
behavior is unchanged when the environment variable is unset. The manifest
`providerBridge.allowedOrigins` list is generated from the built-in provider
and metadata definitions in `nxa-config` during the image build, and the build
fails if any exported origin is missing from the manifest; adding or replacing
a built-in provider therefore requires no website source change.

The broker must distinguish trusted provider traffic from guest shell/tool
traffic using separate channels, not a guest-supplied purpose string alone.
Bind credentials to an exact approved provider origin and permitted routes.
Use no ambient browser cookies. Reject unexpected redirects, local/private
targets and arbitrary credential forwarding. Keep user keys in browser
memory outside VM snapshots; inject only on authorized requests. Audit TUI
and Web key-entry paths before enabling user keys. Never ship a shared secret
in site assets. Start with anonymous inference if key isolation is unresolved.

**Provider acceptance.** Test from the actual preview and production origins.
An OPTIONS result is insufficient. For all Free sources (Kilo and Vireonix),
DeepSeek, OpenAI, Anthropic, OpenRouter and OpenCode Go, record
discovery, actual POST, first SSE chunk, completion, tool call/result,
cancellation, authentication failure and rate limiting. Use deterministic
fixtures in CI; real model calls require opt-in. Test Ollama separately as
a local-service case, not a prerequisite. Never silently switch providers
or replay an uncertain POST through a relay. A failed Fetch may not reveal
whether the provider processed the request.

**Optional relay.** Reserve a deployment-configured secure WebSocket endpoint.
If later approved, require short-lived scoped sessions, destination controls,
private network and metadata blocking at the actual connection, per-session
quotas and abuse limits. Prefer guest end-to-end TLS for native connections.
Test DNS, TCP, UDP, Git HTTPS, SSH, package downloads and disconnects
individually. Reconnecting the tunnel does not restore remote sockets.
Report unsupported inbound listening separately. Without a relay, display
the actual Direct limitations and keep local work usable.

## 8. Checkpoint, persistence and recovery

Use browser-local storage: evaluate OPFS for large blobs and IndexedDB for
the committed generation index and a blob fallback. Check availability and
quota at runtime. A 10 MB image does not imply a 10 MB checkpoint.

| State | Recovery rule |
| --- | --- |
| CPU, RAM, device state and guest processes | Restore only with matching emulator, firmware, device layout, memory and image identity |
| Writable disk, shared filesystem and workspace | Capture all state outside the emulator snapshot in the same generation; keep a separately recoverable workspace export |
| Terminal display and UI selection | Save bounded renderer state or request redraw; preserve unsaved `vi` buffers via machine state |
| Browser handles, provider credentials, network connections | Recreate handles, require fresh credentials when needed, mark interrupted operations explicitly |

Save manually and periodically after dirty activity. On visibility changes
request a best-effort save; never rely on an unload handler. Serialize saves
and allow only one active writer per origin/workspace across tabs.

1. Stop accepting new input, quiesce guest writes, drain pending disk I/O,
   flush filesystems and pause the VM at a consistent boundary. Bound the
   wait; skip a failed automatic save rather than publishing partial state.
2. Capture VM state, disk delta against the immutable base, workspace and
   metadata under a new generation. Resume once an immutable capture exists,
   including on failure. Measure pause time and peak copy memory.
3. Verify lengths and checksums before committing the generation pointer.
   Keep the last known-good generation until the new one is readable.
   Clean abandoned temporary blobs on the next successful startup.
4. On restore, validate compatibility and integrity before loading. Try the
   previous generation if corrupt. For incompatible upgrades, offer the
   matching pinned runtime or a clean boot with recovered workspace. Do not
   silently discard an old checkpoint or replay commands.
5. On quota failure, eviction or unavailable storage, show the actual save
   state and offer workspace export. Reset stops the worker, revokes
   channels and removes only this demo's state.

Treat snapshots as sensitive: RAM can contain prompts, terminal history,
session tokens and manually typed secrets. Keep them local, exclude them
from telemetry, and provide a non-persistent session option. Verify that a
restored guest cannot reuse old browser capabilities or duplicate a live run.

**P4 implementation.** `website/lib/storage/checkpoint-store.js` keeps
namespace metadata and the committed pointer in IndexedDB and writes large
state/workspace blobs to an OPFS namespace directory with an IndexedDB blob
fallback. A generation records SHA-256 and byte lengths for both blobs;
staging writes and reads them back before atomically committing the pointer.
Restore verifies identity and checksums, tries the previous generation when
the current one is corrupt, and promotes the recovered generation. A changed
identity boots clean while retaining the old checkpoint and exposing its
verified workspace tar for explicit recovery. Exclusive Web Locks per
namespace prevent a second tab from writing or resetting shared state.
The Worker rejects new HTTP/PTY input during capture, exports `/workspace` over
hvc3 NXW1 workspace frames (tar, 16 MiB cap, `webProtocol: 2`), briefly pauses
v86 for `save_state()`, resumes once an immutable buffer exists, then persists
and verifies the generation. Periodic dirty-activity saves and
`visibilitychange` request best-effort automatic saves; unload is never used.
`checkpoint.enabled=false` provides a non-persistent session. A first clean
boot automatically saves the installed/ready state before reporting ready
(`checkpoint.saveInitial`, default true), so a return visit restores the clean
guest directly and skips the boot/install window; corrupted or incompatible
existing checkpoints are not overwritten automatically. The guest root
is tmpfs, so the v86 snapshot is authoritative for matching restores; the
workspace archive is the separately recoverable upgrade/export path. Full
Chromium reload during unsaved `vi`, interrupted-save cleanup, two tabs, quota
failure, corrupt data, upgrade recovery and reset passed in P4 evidence.

## 9. Delivery sequence and acceptance evidence

| Phase | Deliverable | Exit check |
| --- | --- | --- |
| P0 | Bridge contract and i686 feasibility spike | Direct/offline fixtures pass; real guest boots, runs `vi` and starts all three nxa surfaces; record blockers and sizes |
| P1 | Reproducible image and guest installer | Cold boot from empty storage with no input; corrupted package rejected; execution profile passes isolation tests |
| P2 | PTYs and authenticated local Web channel | Switch views mid-command, edit a file in `vi`, read it from nxa, stream and cancel a Web run |
| P3 | Provider transport | Browser-origin results per provider; at least one verified zero-key route for interactive AI; no duplicate submission |
| P4 | Checkpoint generations | Reload during unsaved editing, recover after interrupted save, test two tabs, quota failure, corrupt data and upgrade |
| P5 | Website migration and Vercel preview | Responsive layout, keyboard access, localization, verified assets, production-like security headers and no default proxy |
| P6 | Parity review and release | Publish measured capability matrix, unresolved limitations, total download, startup and memory results; decide whether relay work is required |

For P5 select current stable Next.js and Tailwind CSS versions at
implementation time, pin the dependency graph and commit one lockfile.
Keep the landing content statically renderable; initialize the worker once
in the browser. Keep all ten locales, `?lang=`, saved preference, alternate
links and localized failure messages. Adapt the
[translation checker](../../scripts/check-website-i18n.py) and its CI job
to the new source of truth before removing the old HTML. Update
`website/README.md` with build, preview, asset publishing and recovery steps.

Test Chromium, Firefox and Safari on named desktop and mobile devices.
Record unsupported combinations explicitly. Check worker startup under
deployed headers, asset caching, cold/warm time to interactive, memory
pressure, snapshot duration and network bytes. Confirm through browser
network traces that inference and guest traffic do not transit Vercel by
default. Verify the default demo from a fresh browser with no local service.

Follow [workspace test policy](../testing.md): run affected Cargo packages
sequentially, register new integration modules in the required entry points,
and test native Linux with missing `bwrap` as a negative regression. Verify
CLI, TUI, Web, file operations, approvals, command execution, persistence,
plugins, extensions, external dependencies and network tools against the
same release revision. Mark each as passed, failed, blocked or out of scope
with a reason; missing executables are not successful tool executions.

Keep the existing Pages deployment until the preview passes. Coordinate
cutover before merging a site tree the current workflow would publish as
raw source. Retain the prior site and matching immutable assets for rollback.
Use a stable production origin for snapshots; a domain change does not
automatically migrate browser storage. No relay deployment, production
cutover or native sandbox-policy change is authorized by this plan.

**P5 preview implementation.** `website/app/` and `website/components/`
contain the Next.js 16.5.3 App Router landing page with Tailwind CSS 4.3.5,
xterm.js 6.0.0 Terminal/Shell views, a Browser preview tab and a trusted copied
nxa Web shell (`/nxa-web/`) whose same-origin fetch calls are forwarded over
postMessage to the parent Worker's authenticated hvc3 channel; native guest
framing headers remain untouched. `website/scripts/prepare-site.mjs` stages
browser VM modules, assets, trusted Web shell and (when available)
manifest-verified WebVM artifacts/config; generated `public/*` output is
gitignored. All ten locales (140 keys) remain with `?lang=`, stored preference,
localized metadata and alternate links; `scripts/check-website-i18n.py` scans
the Next source and legacy keys while the old static site remains as Pages
rollback.
`next.config.mjs` provides CSP (`worker-src 'self' blob:`,
`wasm-unsafe-eval`, `frame-ancestors 'self'`), `X-Frame-Options: SAMEORIGIN`
for the same-origin trusted shell, nosniff/referrer/permissions policies and
no `X-Powered-By`; `/api/health` has no route and remains 404. A CI website job
runs `npm ci`, build and bridge tests. Chromium preview evidence records
desktop 1440x900 and mobile 390x844 overflow checks, locale switching,
keyboard tabs/skip link, real WebVM first-ready/restore timings, xterm Shell
command, connected trusted nxa Web iframe, Save/reload and zero foreign
requests. Firefox/Safari, named physical devices, real Vercel preview/cutover,
native fullscreen behavior and dedicated-origin hardening remain P5/P6.
