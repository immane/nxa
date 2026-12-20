# WebVM implementation progress

Plan: [Browser Linux demo](../design/19-browser-linux-demo.md). No relay is
deployed, no production deployment was changed, and no native nxa sandbox
policy was changed. Maintenance rule: update this file after each phase so
another model can resume without reading the whole session.

## Environment

- Host: macOS arm64, Docker 29.10.1 with linux/amd64 and linux/386 execution.
- Builder image: `packaging/webvm/builder.Dockerfile` (`nxa-webvm-builder:p1`).
- Rust: 1.99.0, profile `release-linux-package`, locked dependencies.
- Direct pinned build (Buildroot rejected for emulated builder, see P1 notes):
  musl.cc i686-linux-musl cross gcc 11.2.1, Linux 6.18.7, BusyBox 1.38.0,
  libcap 2.78, Bubblewrap 0.13.1.
- Browser check: v86 0.5.494, headless Chromium 160 via Playwright.
- Kernel build cache: `build-p1-inner.sh` pins `KERNEL_BZIMAGE_SHA256`
  (`e8d1dfa1...`) and reuses
  `dist/webvm/cache/kernel/<inputs-sha256>/bzImage` after verifying its hash.
  Cache key covers kernel version/source hash, `linux.config` hash, toolchain
  hash, pinned bzImage hash and `SOURCE_DATE_EPOCH`. A cache-hit rebuild took
  263 s and reproduced identical kernel, rootfs, agent, package and manifest
  hashes; delete the cache directory to force a clean kernel rebuild. Rebuild
  only when kernel inputs change (and refresh the pinned hash deliberately).
- Evidence: P0 [webvm-p0.json](evidence/webvm-p0.json), P1
  [webvm-p1.json](evidence/webvm-p1.json), P2
  [webvm-p2.json](evidence/webvm-p2.json), P3 guest-port proxy
  [webvm-guest-port-proxy.json](evidence/webvm-guest-port-proxy.json), P3
  provider bridge [webvm-p3-provider-bridge.json](evidence/webvm-p3-provider-bridge.json),
  P3 decoupled origins + Kilo zero-key route
  [webvm-p3-kilo-free-router.json](evidence/webvm-p3-kilo-free-router.json),
  P4 checkpoint generations [webvm-p4-checkpoint.json](evidence/webvm-p4-checkpoint.json),
  P5 Next.js preview [webvm-p5-next-site.json](evidence/webvm-p5-next-site.json).

## P0 — complete (2026-12-20)

- [x] Bridge contract in `website/lib/bridge/`: versioned handshake, bounded
      frames, error codes, Direct provider path, Offline mode and a fake relay.
      `npm run test:bridge --prefix website` passes 18 fixtures.
- [x] Cross-compile complete `nxa` CLI for i686 GNU and musl; musl static
      binary runs in the guest.
- [x] Boot a real i686 guest in QEMU and v86/Chromium; verify CLI, `vi`, server,
      embedded Web client and TUI.
- [x] Record P0 sizes, hashes and findings in [webvm-p0.json](evidence/webvm-p0.json).

## P1 — complete (2026-12-20)

Deliverable: reproducible guest image, boot-time private installer, and
sandbox Profile A validation. Evidence: [webvm-p1.json](evidence/webvm-p1.json).

- [x] Reproducible build script: `scripts/webvm/build-p1.sh` (Docker wrapper)
      and `scripts/webvm/build-p1-inner.sh` (Linux direct build).
      - All source archives are pinned by version and SHA-256, cached under
        `dist/webvm/cache/downloads` (ignored).
      - `write-manifest.py` emits `dist/webvm/manifest.json` with artifact
        sizes, hashes and protocol constants.
      - Fixed `SOURCE_DATE_EPOCH=1797494600`, `KBUILD_BUILD_TIMESTAMP`,
        deterministic BusyBox config, normalized rootfs mtimes, cpio
        `--reproducible`, `gzip -n -9`.
      - Buildroot 2026.08 was tested and dropped: `linux/Config.in` selects
        host-kmod -> host-meson -> from-source host-cmake; in emulated Docker
        this exceeded 30 minutes. No Buildroot files remain in the tree.
- [x] Private boot installer: `packaging/webvm/installer/nxa-webvm-install.c`
      + `sha256.c`, cross-compiled static. Protocol v1 over virtio-console
      `/dev/hvc0`: READY/BEGIN/DATA/ACK/COMMIT/INSTALLED/ERROR, 4000-byte
      chunks, stop-and-wait ACK flow control, SHA-256, build-ID check,
      mkstemp staging, fsync + fchmod + rename, directory fsync, cleanup on
      failure, 45 s host deadline. Host helpers are
      `scripts/webvm/installer_protocol.py` and `installer-protocol.mjs`.
- [x] Rootfs bootstrap: `packaging/webvm/rootfs/init` mounts tmpfs `/newroot`,
      copies rootfs and `switch_root`s into it (so Bubblewrap's `pivot_root`
      works), then `/etc/init.d/rcS` brings up loopback, runs the installer
      synchronously before getty, and prints `NXA_WEBVM_READY installed|failed`.
- [x] Sandbox Profile A: static Bubblewrap 0.13.1 + static libcap 2.78,
      kernel config includes POSIX timers, 32-bit compat time, virtio-console,
      namespaces (USER/PID/NET/UTS/IPC), SYSVIPC, cgroups.
- [x] Final sizes (manifest):
      - `nxa-webvm-bzImage`: 1,597,952 bytes, sha256 `e8d1dfa1...`
      - `nxa-webvm-rootfs.cpio.gz`: 628,875 bytes, sha256 `30807f03...`
      - **Base Linux image: 2,226,827 bytes** (limit 10,000,000)
      - `nxa-i686-linux-musl`: 4,995,900 bytes, sha256 `b5c8935b...`
      - `nxa-webvm-install`: 37,884 bytes
- [x] QEMU final run passed in 21.2 s (boot marker 8.8 s): installer accepted
      4,995,900 bytes, CLI, `vi`, server `/health`, 57,550-byte Web page,
      Bubblewrap isolation checks (writable workspace, read-only `/etc`,
      private `/tmp`, unshare-all network denial, `--share-net` success,
      process teardown), TUI render/return.
- [x] v86 final run passed in 18.7 s (install 8.4 s, boot marker 8.5 s):
      same installer + CLI + vi + Web + Bubblewrap checks + TUI.
- [x] Corrupt package tests passed:
      - PTY state machine tests: valid install, corrupt digest rejected with
        prior binary intact, wrong build ID rejected before staging, timeout.
      - QEMU fresh rootfs + corrupt package: rejected, no `/usr/bin/nxa`.
      - QEMU rootfs with sentinel `/usr/bin/nxa` + corrupt package: rejected,
        sentinel preserved, no staging file remains.
- [x] Reproducibility observations: kernel `e8d1df...` matched across two clean
      builds of the final kernel config; rootfs `08d22a...` matched across two
      clean builds before the intentional `/init` + chunk-size changes; the
      final rootfs `30807f...` was rebuilt once after those input changes.

### P1 pitfalls / implementation notes

1. **Buildroot:** selecting `BR2_LINUX_KERNEL` unconditionally selects
   `BR2_PACKAGE_HOST_KMOD`; Buildroot 2026.08 kmod uses host-meson + host-cmake.
   On emulated amd64 Docker this stalls for 20-30+ minutes. Direct pinned build
   avoids host-cmake entirely and is what `build-p1.sh` runs.
2. **musl-cross defaults:** toolchain is static-PIE by default. BusyBox needs
   `CONFIG_EXTRA_CFLAGS/LDFLAGS="-no-pie"` (hardware SHA text relocations).
   Bubblewrap static link needs libcap built with `SHARED=no` and `-static`
   in the Meson cross file.
3. **virtio-console RX:** Linux allocates `PAGE_SIZE` (4096) RX buffers.
   Installer DATA chunks are 4000 bytes so a 12-byte frame header + payload
   fits one v86 buffer. 16 KB chunks caused v86 timeout while QEMU worked.
4. **initramfs root:** Bubblewrap `pivot_root` fails with `EINVAL` on rootfs.
   `/init` copies the rootfs to a tmpfs mount and `switch_root`s before running
   `/sbin/init`; boot cmdline must use `rdinit=/init`.
5. **IPC namespace:** `CONFIG_IPC_NS` is dropped unless `CONFIG_SYSVIPC=y`;
   `bwrap --unshare-all` then fails with EINVAL.
6. **Installer bugs fixed during tests:** send ACK 0 after BEGIN; copy the
   32-byte expected digest out of the reusable payload buffer before reading
   DATA frames; gate chunk size to 4000.

### Current files

- `packaging/webvm/`: `builder.Dockerfile`, `linux.config`, `busybox.config`,
  `patches/busybox/`, `rootfs/` (`init`, rcS, inittab, profile, passwd/group,
  hostname, motd, build-id), `installer/` C sources,
  `agent/nxa-webvm-agent.c`.
- `scripts/webvm/`: `build-p1.sh`, `build-p1-inner.sh`, `write-manifest.py`,
  `installer_protocol.py`, `installer-protocol.mjs` (re-export shim),
  `test-installer.py`, `guest_channels.py`, `guest-channels.mjs`
  (re-export shim), `smoke-guest.py` (QEMU), `spike-v86.mjs` (P2 browser),
  `spike-v86-guest-proxy.mjs` (Worker/port-proxy browser smoke),
  `fixtures/` (test-only mock model/HTTP app/ports).
- `website/lib/bridge/`: Direct/Offline/fake-relay contracts + 18 tests.
- `crates/nxa-openai/src/provider/bridge_transport.rs`: opt-in WebVM Provider
  Bridge Unix-socket transport.
- `website/lib/vm/`: canonical `guest-channels.js`, `installer-protocol.js`,
  `worker.js`, `client.js`, `sandbox.js`, `guest-port-limits.js`,
  `provider-bridge-protocol.js`, `provider-bridge-host.js`.
- `website/demo/`: dedicated isolated guest-port preview shell (not the
  marketing page).
- `scripts/webvm/spike-v86-provider-bridge.mjs`: Worker Provider Bridge
  deterministic fixture + opt-in live probe.

Generated ignored artifacts: `dist/webvm/` (`manifest.json`,
`nxa-webvm-bzImage`, `nxa-webvm-rootfs.cpio.gz`, `nxa-i686-linux-musl`,
`nxa-webvm-install`, `nxa-webvm-agent`, `cache/`).

## P2 — complete (2026-12-20)

Deliverable: persistent TUI/Shell PTYs and an authenticated local Web proxy
over private virtio-console channels. Evidence:
[webvm-p2.json](evidence/webvm-p2.json).

- [x] Guest agent `packaging/webvm/agent/nxa-webvm-agent.c` (static i686,
      `/usr/libexec/nxa-webvm-agent`):
      - `pty --channel /dev/hvc1 --mode tui` and `--channel /dev/hvc2 --mode shell`.
        Owns a PTY for `/usr/bin/nxa tui` or `/bin/sh -l` as user `nxa`
        (uid/gid 1000), cwd `/workspace`. Frames magic `NXP1`:
        ATTACH/INPUT/RESIZE/DETACH/RESTART + READY/OUTPUT/EXIT/ERROR,
        12-byte header, payload <= 4000 bytes. Detached output is buffered in
        a bounded 64 KiB ring; a nonblocking 128 KiB input queue accepts pastes.
        DETACH only stops forwarding (process keeps running); RESTART is allowed
        after exit; current rows/cols are preserved. If background jobs linger
        after the managed shell exits, the agent drains buffered output, closes
        the master and still reports EXIT.
      - `web --channel /dev/hvc3`: starts `nxa server --port 0 --tools real
        --tools-root /workspace --auth-token-env NXA_WEBVM_SERVER_TOKEN` as
        `nxa`; generates a per-boot 64-hex token from `getrandom`, keeps it in
        guest memory, rewrites `Host: 127.0.0.1:<port>` and `Authorization:
        Bearer <token>` on every proxied request, and strips caller
        Host/Authorization/Connection headers. Frames magic `NXW1`:
        OPEN/REQUEST/END/CANCEL + RESPONSE/CLOSE/ERROR; 8 concurrent streams,
        1 MiB request cap, streaming response frames <= 3800 bytes; server
        logs drained, server crash fails open streams, server killed on close.
      - Spawned PTY/server children reset signal dispositions and mask. rcS
        launches agents as shell background jobs, which left SIGINT/SIGQUIT
        ignored across exec and silently broke Ctrl-C and traps in the Shell
        PTY.
- [x] Rootfs: `nxa` uid/gid 1000 in passwd/group, `/home/nxa` owned by nxa,
      `/init` copies `/home`, rcS chowns `/workspace` + `/home/nxa`, copies an
      optional test config `/etc/nxa-webvm/config.json` only if present,
      launches the three channel agents after a successful install, and waits
      for their ready markers before printing `NXA_WEBVM_READY installed`.
      `/usr/bin/true -> busybox` added for nxa's Bubblewrap initialization
      probe.
- [x] Host clients: `scripts/webvm/guest_channels.py` (QEMU smoke) and
      `scripts/webvm/guest-channels.mjs` (pure ESM used by browser tests:
      frame codec, PtyChannel, WebChannel, HttpStream headers/SSE/cancel).
- [x] Test-only fixture under `scripts/webvm/fixtures/`: deterministic
      OpenAI-compatible `nxa-mock-model.c`, revision-2 `mock-config.json`, and
      `server.env`. Only test rootfs variants install them; the production
      rootfs contains no config, provider, or mock binary.
- [x] QEMU production and fixture rootfs runs passed: installer, Shell PTY
      attach/Ctrl-C/UTF-8/6000-byte multi-frame paste/`vi`/resize/detach-reattach/
      exit-restart, TUI render/resize/detach-reattach, Web channel `/health` and
      authenticated `/config`, native `X-Frame-Options: DENY` and CSP
      `frame-ancestors 'none'`, Origin 403 and Host/Authorization rewrite 200,
      plus fixture real runs: model-driven `host_exec` writing
      `/workspace/host-exec.txt` inside Bubblewrap, model `host_read` reading
      the `vi`-edited `pty.txt`, SSE streaming + cancel terminal event, and
      transport WEB_CANCEL close status 1; P1 serial CLI/vi/server/bwrap/TUI
      checks still pass.
- [x] v86/Chromium production and fixture rootfs runs passed the same P2
      channel checks and P1 checks; v86's four virtio-console ports map
      hvc0..hvc3 as designed.
- [x] P1 regressions rerun: installer PTY state-machine tests 4/4, corrupt
      package QEMU fresh + sentinel rejection, website bridge tests 18/18.
- [x] Final P2 artifacts from the clean build (`manifest.json`):
      - `nxa-webvm-bzImage`: 1,597,952 bytes, sha256 `e8d1dfa1...` (matches P1)
      - `nxa-webvm-rootfs.cpio.gz`: 667,068 bytes, sha256 `35f84f8d...`
      - **Base Linux image: 2,265,020 bytes** (limit 10,000,000)
      - `nxa-webvm-agent`: 66,556 bytes, sha256 `fa94d844...`
      - `nxa-i686-linux-musl`: 4,995,900 bytes, sha256 `b5c8935b...`
      - `nxa-webvm-install`: 37,884 bytes, sha256 `df98fb57...`
      - manifest includes channel mapping (`hvc0`..`hvc3`), 12-byte frame
        header, 4000-byte payload cap and runtime user `nxa` (1000:1000).

### P2 pitfalls / implementation notes

1. **rcS background signals:** BusyBox ash sets SIGINT/SIGQUIT to SIG_IGN for
   asynchronous jobs; agents inherited that across exec and passed it to PTY
   shells, so `^C` echoed but never interrupted jobs. `reset_child_signals()`
   fixes both PTY and server children.
2. **PTY cleanup:** the child must close its inherited master fd; after a shell
   exits with background jobs still holding the slave, drain remaining output
   and close master on EAGAIN before emitting EXIT.
3. **v86 multiport:** v86 0.5.494 implements 4 virtio-console ports with bus
   events `virtio-console{0..3}-output-bytes` and `...-input-bytes`. Each host
   input call consumes one 4096-byte guest RX buffer (16 queued); frames stay
   <= 4000-byte payloads and browser sends pace frames with eval/yield.
4. **Mock fixture header case:** nxa's HTTP client emits lowercase
   `content-length:`. The fixture's case-sensitive header search worked in QEMU
   when headers+body coalesced in one recv, but failed in v86 when body arrived
   separately; parse headers case-insensitively.
5. **Cancel then submit:** immediately after a canceled run's terminal event,
   the next `POST /sessions/{id}/runs` can return 409 `{"reply":"busy"}` until
   the runtime snapshot settles; clients retry only on that rejected response
   (409 creates no run, so no duplicate prompt).
6. **Production TUI:** with no configured provider, `nxa tui` shows the
   onboarding screen (`Connect a provider`), not the version footer; channel
   checks assert ANSI output + `nxa`, while fixture rootfs also verifies real
   model runs.
7. **Renderer decision:** xterm.js 6.0.0 is suitable for the P5 renderer; the
   P2 channel client is renderer-agnostic and no website dependency was added
   yet. CJK width/IME/xterm.js rendering tests remain P5.

## P3 preparation — controlled guest-port proxy (2026-12-20)

Deliverable: allowlisted loopback guest-port HTTP/SSE forwarding over hvc3, a
Worker/MessageChannel browser transport, and an isolated preview shell that
never injects guest HTML into the marketing page or weakens nxa headers.
Evidence: [webvm-guest-port-proxy.json](evidence/webvm-guest-port-proxy.json).

- [x] Guest agent hvc3 extension (`packaging/webvm/agent/nxa-webvm-agent.c`):
      `WEB_OPEN` accepts an optional 2-byte BE guest port; empty payload keeps
      the managed nxa server target. Explicit ports must be in
      `/etc/nxa-webvm/guest-ports` (root-owned, production empty/default
      deny, max 16) and never include the managed ephemeral nxa port.
      Generic proxy enforces `127.0.0.1:<port>`, methods GET/HEAD/POST,
      64 KiB request cap, 1 MiB response cap, 4 concurrent guest streams
      (8 total streams), origin-form HTTP/1.1 validation, rejects
      Transfer-Encoding/Upgrade, rewrites Host, and strips hop-by-hop headers.
      Managed nxa target keeps hidden per-boot bearer injection and Origin
      checks; allowlisted ports preserve caller `Authorization`/`Cookie` and
      never receive the nxa bearer.
- [x] Browser Worker + MessageChannel transport (`website/lib/vm/worker.js`,
      `client.js`, `guest-port-limits.js`; canonical `guest-channels.js` and
      `installer-protocol.js` moved under `website/lib/vm/` with scripts
      re-export shims):
      - Worker runs v86, verifies the package SHA-256, installs nxa over
        hvc0 and owns hvc3; dedicated MessagePort carries generation-bound
        hello + streaming request RPC (`request.start`, `request.cancel`,
        `response.head/chunk/end/cancelled/error`).
      - Worker independently validates allowed ports, methods, paths,
        forbidden headers, request size, header count/bytes, total/guest
        concurrency, response header/body caps and package identity.
      - Official client exposes `openStream`/`request`; streaming backpressure
        is bounded by the response cap; cancellation maps to guest
        `WEB_CANCEL`.
- [x] Isolated presentation (`website/demo/index.html`, `shell.js`,
      `website/lib/vm/sandbox.js`): guest HTML/JS only runs in a sandboxed
      iframe (`sandbox="allow-scripts"`, no `allow-same-origin`, no top
      navigation/forms/popups, `referrerpolicy=no-referrer`) with an inline
      CSP meta. Responses carrying `X-Frame-Options` or CSP `frame-ancestors`
      are refused with a notice rather than weakening native nxa headers;
      marketing `website/index.html`/`main.js` are untouched.
- [x] Test-only fixture (`fixtures/nxa-guest-http.c`, `fixtures/guest-ports`)
      starts a fork-per-client loopback app on 18080 for QEMU and v86 Worker
      tests; production rootfs remains free of fixture binary/config and its
      guest-ports allowlist is empty.
- [x] Tests passed:
      - QEMU final production (boot 9.2 s, total 30.0 s): P1/P2 checks and
        production allowlist default-deny port 18080.
      - QEMU final fixture (boot 8.2 s, total 32.3 s): allowlist/auth
        preservation/no token leak/POST/method/size/response-cap/native
        headers/SSE/concurrency/cancel plus P2 mock runs and P1 checks.
      - v86 Worker production (ready 2.95 s, total 3.19 s): nxa native
        headers/auth/origin, host limits, sandbox native-header block,
        production port denial.
      - v86 Worker fixture (ready 3.63 s, total 4.53 s): guest proxy,
        auth preservation, SSE, cancel, concurrency, sandbox HTML script
        isolated with origin `null` and parent DOM untouched, `/forbid`
        framing headers blocked.
      - Regressions: corrupt package fresh/sentinel QEMU passed; P2 v86
        production/fixture spikes passed; installer PTY tests 4/4; website
        bridge tests 18/18.
- [x] Final artifacts (`manifest.json`): kernel 1,597,952 B
      `e8d1dfa1...` (cache reuse); rootfs 668,427 B `74634f7c...`;
      base image **2,266,379 B**; agent 66,556 B `f1b77763...`; manifest
      `channels.guestPortProxy` records allowlist/methods/limits/auth and
      production `allowedPorts: []`.
- [x] P3 provider transport, decoupled manifest origins and Kilo zero-key Free
      route implemented; deterministic fixture and live WebVM Kilo completion +
      `host_exec` passed (see P3 in-progress section below for remaining keyed
      matrix items).

### Guest-port proxy notes / limits

1. `guest-ports` is root-owned and baked into the image; changing it requires
   a rebuild and manifest update. Tests use a fixture-only rootfs variant
   (hash in evidence) with port 18080; at P3 the production file had no ports,
   while the current preview image bakes `3000`, `4173`, `5173`, `8000`,
   `8080`, `8888` (see the 2026-12-21 section below).
2. Request bodies are unbuffered into memory up to 64 KiB in the guest agent;
   responses stream up to 1 MiB. WebSocket/Upgrade, arbitrary hostnames,
   arbitrary ports and methods outside GET/HEAD/POST are rejected.
3. The generic sandbox deliberately refuses responses with `X-Frame-Options`
   or `frame-ancestors`; the current Browser tab preserves that refusal inside
   an opaque-origin sandboxed iframe, and the trusted nxa Web client uses its
   dedicated shell/transport adapter in P5 rather than bypassing those headers.
4. Worker v86 needs nested blob workers for its yield timer; deploy an
   appropriate worker/CSP policy in P5 and test cross-origin isolation there.
5. Demo shell fetches a runtime `/webvm/config.json`; the local spike server
   provides it. P5 must publish the manifest/asset config at the final site
   origin and keep the isolated demo shell separate from the marketing page
   and its security headers.

## P3 — in progress (2026-12-20)

Deliverable: browser Provider Bridge transport, build-generated manifest
origins and Kilo zero-key Free route are implemented; live zero-key browser
completion and live model-driven `host_exec` passed. Remaining P3 work is the
keyed provider matrix and user-key browser hardening. Evidence:
[webvm-p3-provider-bridge.json](evidence/webvm-p3-provider-bridge.json) and
[webvm-p3-kilo-free-router.json](evidence/webvm-p3-kilo-free-router.json).

- [x] Guest Provider Bridge channel: `provider` agent mode reuses hvc0 only
      after the installer exits; Unix socket `/run/nxa-webvm/provider.sock`
      (owner `nxa`, mode 0600); NXB1 framing with metadata <=16 KiB, body
      <=8 MiB, 8 concurrent streams; relays frames/cancel without parsing
      provider traffic; rcS starts it after install and waits ready; profile
      and PTY/server children export `NXA_WEBVM_PROVIDER_SOCKET`.
- [x] Rust transport (`crates/nxa-openai/src/provider/bridge_transport.rs`):
      opt-in on `NXA_WEBVM_PROVIDER_SOCKET` (or test setter); converts HTTPS
      request head/body to structured metadata+body frames and rebuilds
      status/headers/body for the existing `stream_response` parser. Provider
      selection, encoding, SSE, tool validation, usage and retry rules stay in
      Rust. Metadata discovery (`read_metadata_response`) uses the bridge too.
      Bridge errors are static terminal errors (`DoNotRetry`), so uncertain
      browser fetch failures do not replay POSTs. Native nxa behavior is
      unchanged when the env var is unset.
- [x] Worker bridge host (`provider-bridge-protocol.js`,
      `provider-bridge-host.js`, `worker.js`): switches hvc0 from installer to
      Provider Bridge after INSTALLED, uses existing Direct/Offline bridge with
      configured HTTPS origins, validates metadata/headers/size/concurrency,
      streams HEAD/DATA/CLOSE/ERROR frames, aborts fetch on guest cancel.
      Manifest adds `providerBridge` protocol metadata and generated origins.
- [x] Manifest origin decoupling: `nxa_config::presets::provider_bridge_origins`
      exports every built-in HTTPS preset origin plus `models.dev`; the
      `provider-origins` example feeds `write-manifest.py`; the build verifies
      the manifest list exactly and fails if any origin is missing. The live
      probe reads allowed origins from the manifest and selects providers from
      discovery or `--live-model`; `website/` source needed no change for Kilo.
- [x] Kilo Free source: `Kilo` is first in `FREE_SOURCES` with endpoint
      `https://ai-gateway.kilo.ai/api/v1` and reviewed model
      `kilo-auto/free`; TUI/Web/README consent and warnings updated. Kilo's
      duplicate empty terminal finish/usage chunk is accepted without allowing
      post-finish content or tool fragments.
- [x] Deterministic browser test passed (Worker ready 3.53 s, total 4.72 s):
      real guest nxa server created a bridge-provider session; Rust SSE POST
      reached browser fetch with fixture bearer + browser Origin and one POST;
      `host_exec` tool call/result two-turn round trip; streaming cancellation
      aborted browser fetch with one POST; CORS-rejected response and 401 both
      terminated with one POST (no replay).
- [x] **P3 zero-key exit check passed:** real WebVM `--live-free` ran with the
      production rootfs and final package: Free catalog returned
      `free/Kilo/kilo-auto/free` first; the actual guest nxa -> Provider Bridge
      -> browser DirectBridge fetch -> Kilo Gateway SSE completed `pong` in
      1.78 s with no API key. A live-probe `--live-tool` run also completed a
      model-driven `host_exec` round trip returning `webvm-live-tool` in
      3.99 s. OVHcloud remained `RateLimited` 429/`DoNotRetry` (annual quota
      exhausted); Vireonix remained `Protocol` browser CORS rejection with no
      fallback or relay.
- [x] Rust tests: `cargo test -p nxa-openai` 51 unit (1 ignored) + 69
      provider + 10 runtime tests passed, including 4 bridge transport tests
      and the new duplicate-empty-terminal usage-chunk regression; `nxa-config`,
      `nxa-tui` and `nxa-server` suites passed.
- [x] Final artifacts (`manifest.json`): kernel 1,597,952 B `e8d1dfa1...`
      (cache reuse); rootfs 670,576 B `531ecb04...` (byte-identical reuse);
      base image **2,268,528 B**; agent 70,652 B `0dcebab0...`; package
      5,016,380 B `c43f0786...`; manifest `allowedOrigins` includes
      `https://ai-gateway.kilo.ai` and all other built-in origins.
- [x] Regressions passed: QEMU final production (boot 15.5 s, total 37.2 s)
      and fixture (boot 8.7 s, total 33.1 s); corrupt package fresh/sentinel;
      Worker guest-port proxy production/fixture; P2 v86 production (25.5 s);
      installer PTY tests 4/4; website bridge tests 18/18; web i18n/inbox
      19/19.
- [ ] Provider matrix from actual preview/production origins with opt-in keys
      for DeepSeek, OpenAI, Anthropic, OpenRouter and OpenCode Go; add
      Responses/Anthropic deterministic fixtures for transport coverage.
- [ ] Before enabling real user keys: move keys into browser memory outside
      VM snapshots, bind credentials to exact origin + permitted routes, audit
      TUI/Web key-entry paths, and test separate preview/production origins.
- [ ] Review browser/network-layer POST retry behavior: during fixture
      development Chromium made two POST connections 2 ms apart when the test
      server reset the socket before any response bytes. nxa does not replay
      bridge failures, and the deterministic test uses a CORS-rejected
      response (one POST); absolute POST-at-most-once across browser transport
      resets needs explicit acceptance/review.

## P3 — next steps

1. Run the full provider acceptance matrix with opt-in keys and deterministic
   Responses/Anthropic protocol fixtures, recording discovery, POST, first SSE
   chunk, completion, tool call/result, cancellation, auth failure and rate
   limiting per provider from browser origins. Re-check OVHcloud when its
   anonymous quota resets, but Kilo now covers the zero-key path.
2. Harden credential handling (browser memory, route-level binding, no keys in
   snapshots/logs, TUI/Web key-entry audit, preview/production origin tests)
   and review browser/network-layer POST retry behavior before enabling real
   user keys.
3. Keep the optional relay unadvertised until a compatible deployment exists.

## P4 — complete (2026-12-20)

Deliverable: browser-local checkpoint generations with OPFS blobs, IndexedDB
pointer/metadata and IndexedDB blob fallback; single-writer locking; explicit,
periodic-dirty and visibility automatic saves; verified restore; corrupt-data
fallback; incompatible-upgrade workspace recovery; quota failure handling and
namespace-scoped reset. Evidence:
[webvm-p4-checkpoint.json](evidence/webvm-p4-checkpoint.json).

- [x] Storage module (`website/lib/storage/checkpoint-store.js`): namespace
      records in IndexedDB store generation metadata and one atomic pointer;
      state/workspace blobs use OPFS namespace directories with IndexedDB
      fallback. Stage computes SHA-256/length, writes and reads back both
      blobs, then commits the pointer; restore verifies identity, lengths and
      digests. Current + previous generations are retained; abandoned staged
      blobs are cleaned on next startup. `navigator.storage.estimate()` checks
      quota before stage and `QuotaExceededError` maps to a typed quota result.
- [x] Single-writer ownership: exclusive Web Lock per checkpoint namespace;
      a second tab boots non-writable with state `locked` and cannot save or
      reset; first tab state is unchanged.
- [x] Workspace export/import: hvc3 NXW1 workspace frames (export=5,import=6,
      data=7,end=8; `webProtocol` manifest 2); guest agent runs BusyBox tar of
      `/workspace` (max 16 MiB), extracts and chowns to 1000:1000. Client and
      Worker expose workspace export/import/recovery RPCs.
- [x] Worker lifecycle (`website/lib/vm/worker.js`, `client.js`): checkpoint
      identity covers format, build id, protocol, emulator/firmware/kernel/
      initrd URLs, optional kernel/initrd hashes, cmdline, memory/VGA sizes and
      package identity. A first clean boot with no pointer automatically saves
      the installed/ready state before `ready` (`checkpoint.saveInitial`,
      default true); return visits restore it directly without guest boot or
      nxa install. Save rejects new HTTP/PTY input during capture, exports
      workspace, pauses v86 within a bound, captures `save_state()`, resumes
      immediately, then stages/commits storage. Restore uses identical device
      options with `autostart:false`, restores state, runs, and confirms guest
      `/health`; corrupt current falls back to previous and promotes it;
      incompatible identity boots clean and retains the old checkpoint plus
      explicit recovered workspace. Non-persistent mode is
      `checkpoint.enabled=false`.
- [x] P4 browser smoke passed (`spike-v86-checkpoint.mjs`, 24.8 s):
      - first clean boot completed guest install and automatically saved the
        clean checkpoint in 3.4 s; a return page reload restored it in 0.19 s
        and skipped boot/install;
      - real guest PTY created `/workspace/checkpoint.txt` and an unsaved `vi`
        buffer; manual save (18,699,240 B state, 2,560 B workspace, 65 ms VM
        pause, 203 ms wall) and page reload restored in 0.13 s; live `vi`
        returned from the restored state, `:wq` persisted `unsaved-buffer-text`
        and the workspace file was present;
      - second generation retained; corrupting current state blob restored the
        previous valid generation and promoted it (21 ms second pause);
      - staged-but-uncommitted save left the prior pointer intact and orphan
        blobs were removed on reopen; simulated QuotaExceededError returned
        quota and left the pointer empty; namespace reset preserved an
        unrelated namespace;
      - second tab detected the writer lock and could not save/reset;
      - changed `kernelSha256` caused a clean boot that retained the old
        checkpoint pointer and recovered `/workspace/upgrade.txt` via explicit
        `recoverWorkspace`;
      - reset stopped the worker, cleared only that namespace and next boot was
        fresh; non-persistent mode rejected saves; dirty periodic autosave and
        `visibilitychange` autosave both created generations.
- [x] Final artifacts (`manifest.json`): kernel 1,597,952 B `e8d1dfa1...`
      (cache reuse); rootfs 672,015 B `b2980796...`; base image
      **2,269,967 B**; agent 74,748 B `aab52389...`; package 5,016,380 B
      `c43f0786...`; manifest adds `channels.workspaceExport`, `checkpoint`
      metadata and `webProtocol: 2`.
- [x] Regressions passed: QEMU production (boot 8.5 s, total 29.2 s), fixture
      (boot 8.3 s, total 32.0 s), corrupt package fresh/sentinel; Worker
      provider-bridge fixture (4.0 s), guest-port proxy production (3.1 s) and
      fixture (4.0 s) rerun after automatic initial save; P2 v86 (25.0 s);
      installer protocol 4/4; website bridge tests 18/18.

### P4 notes / limits

1. The guest root is tmpfs/initramfs with no block disk; the v86 snapshot is
   the authoritative CPU/RAM/device/tmpfs state. Workspace tar is the separate
   recoverable export for incompatible upgrades (max 16 MiB), not a disk delta.
2. Workspace export runs before the brief VM pause; background guest writes
   racing the export are not filesystem-frozen. Matching restores use the VM
   snapshot; the tar covers upgrade/export recovery.
3. P4 was verified in headless Chromium on macOS arm64 only. Firefox/Safari,
   mobile devices, browser peak memory/RSS and production-like timing remain
   P5/P6. No production deployment or relay was added.

## P5 — in progress (2026-12-20)

Deliverable: Next.js 16.5.3 + React 19.3.1 + Tailwind CSS 4.3.5 site with
the client-side WebVM workspace integrated and a production-like Chromium
preview. Evidence: [webvm-p5-next-site.json](evidence/webvm-p5-next-site.json).
Remaining P5 exit work: Firefox/Safari/named mobile devices, real Vercel
preview deployment/cutover, native fullscreen/device checks and final asset
publishing on the preview origin.

- [x] Dependencies pinned in `website/package.json`/`package-lock.json`:
      Next 16.5.3, React 19.3.1, Tailwind 4.3.5, `@tailwindcss/postcss`
      4.3.5, `@xterm/xterm` 6.0.0, `@xterm/addon-fit` 0.11.0 (48 packages).
      `npm run build --prefix website` uses Next production build with
      webpack; `/` is statically prerendered. CI adds a website job
      (`npm ci`, build, bridge tests).
- [x] Landing page migrated to `website/app` + `website/components` with
      visual identity, features panel at 00 in the hero slot, full-width
      WebVM live workspace at 01, install at 02, copy controls, responsive
      layout, Tailwind CSS integration, ten locales (132 keys each), `?lang=`
      sync, saved `nxa.locale`, localized metadata and alternate hreflang
      links. `scripts/check-website-i18n.py` now scans Next source plus legacy
      keys and passes `10 locales, 132 keys each`. Sections 02–05
      (surfaces/numbers/architecture/trust) were removed from the page;
      their locale keys remain for legacy-site compatibility.
- [x] WebVM workspace (`WebVmWorkspace.jsx`): real client-side Worker via the
      staged `/webvm/config.json` from `dist/webvm/manifest.json`; xterm.js
      Terminal attached to hvc1 nxa TUI; xterm.js Shell attached to hvc2;
      Web view renders the trusted copied nxa Web shell from
      `crates/nxa-server/web` under `/nxa-web/` with a MessageChannel transport
      shim forwarding API fetch streams through the parent Worker hvc3
      authenticated proxy. Save, Reset (confirm), Fullscreen, resizable
      workspace, WAI-ARIA tabs and skip link are wired. First clean boot
      automatically saves the initial checkpoint; reload restores it.
- [x] Asset staging (`website/scripts/prepare-site.mjs`, generated `public/*`
      gitignored): copies `website/lib/{vm,bridge,storage}`, marketing assets,
      rewritten trusted nxa-web shell; copies `dist/webvm` artifacts and
      pinned v86/firmware when provided and writes `/webvm/config.json`
      including manifest kernel/rootfs/package hashes and DirectBridge
      provider origins. Missing assets build cleanly and show an explicit
      unavailable notice with download links.
- [x] Security headers (`next.config.mjs`): CSP with `worker-src 'self'
      blob:`, `wasm-unsafe-eval`, `frame-ancestors 'self'`;
      `X-Frame-Options: SAMEORIGIN` (same-origin trusted Web shell; native
      guest server headers untouched); `X-Content-Type-Options: nosniff`,
      `Referrer-Policy`, `Permissions-Policy`, no `X-Powered-By`; immutable
      cache for `/webvm-assets/*`, revalidate `/webvm/lib/*`; `/api/health`
      404 and no default proxy.
- [x] `scripts/webvm/spike-next-site.mjs` Chromium preview passed in 5.8 s:
      - headers, SSR content/install command, 10 locale options and hreflang
        alternates, `/api/health` 404;
      - desktop 1440x900 and mobile 390x844 overflow checks passed;
      - zh-CN URL locale/title, ja selector + URL sync, saved locale across
        navigation;
      - surface/workspace Arrow-key tabs and skip-link first Tab focus passed;
      - real WebVM first ready in 3.68 s (first clean checkpoint saved);
      - xterm Shell command executed through real guest PTY;
      - trusted nxa Web iframe reached `Connected` against the guest server;
      - Save button created a checkpoint; reload restored in 141 ms;
      - 174 page requests were same-origin (zero foreign requests); no
        default server proxy.
      - Screenshots generated in test out-dir (`desktop.png`, `mobile.png`).
- [x] `website/README.md` documents Next dev/build/preview, asset staging,
      security headers, i18n check, WebVM views and rebuild/recovery/rollback.
- [ ] Firefox/Safari/WebKit and named physical desktop/mobile device matrix
      (only Playwright Chromium was installed); real Vercel preview deploy and
      production cutover; native fullscreen API behavior in headless Chromium
      remained unverified (button wired; flag false).
- [ ] P5/P6 production hardening decisions: dedicated origin for the trusted
      Web shell instead of same-origin iframe; narrower CSP `connect-src`
      strategy; P3 keyed provider matrix/browser key handling.

### P5 notes / limits

1. The legacy `website/index.html`, static assets, i18n and `demo/` remain so
   the GitHub Pages workflow continues to publish a working rollback site.
   Cutover to Next.js/Vercel must be coordinated before removing the legacy
   page; a production domain change does not migrate browser checkpoints.
2. No Vercel deployment was performed. Vercel/CI without local `dist/webvm` or
   v86/firmware still builds; the demo shows unavailable until immutable assets
   and `/webvm/config.json` are published.
3. `prepare-site.mjs` output under `website/public/{assets,nxa-web,webvm,
   webvm-assets}` and `website/.next`/`node_modules` are gitignored; clean
   rebuild with `npm ci && npm run build`.

## Browser preview tab and automatic workspace rules (2026-12-21)

Deliverable: fixed guest loopback preview ports, a BusyBox static preview
server, an opaque-origin website Browser tab, and automatic AGENTS.md
instruction loading for nxa inside the guest. The user approved rebuilding
the WebVM rootfs/image for this feature.

- [x] Production guest allowlist (`packaging/webvm/rootfs/etc/nxa-webvm/guest-ports`):
      fixed preview ports `3000`, `4173`, `5173`, `8000`, `8080`, `8888`;
      manifest `channels.guestPortProxy.allowedPorts` matches the rootfs file.
- [x] BusyBox `httpd` enabled (`CONFIG_HTTPD=y`, default port `8000`,
      ranges/ETag/Last-Modified/Date/SetUID features enabled); `rcS` starts it
      as `nxa` on `127.0.0.1:8000` serving `/workspace/site`, which contains a
      default `index.html`. `/etc/httpd.conf` adds JSON, module, font, media,
      webp/avif/ico and wasm MIME types missing from BusyBox's built-in table.
- [x] Guest rules (`packaging/webvm/rootfs/workspace/AGENTS.md`): documents
      the restricted browser Linux environment, fixed ports and preview
      limits, static-site workflow, provider bridge/CORS behavior, no
      persistent background processes from `host_exec`, and checkpoint limits.
- [x] Automatic workspace instructions (`crates/nxa-bootstrap/src/instructions.rs`):
      Local sessions read only `AGENTS.md` from the selected workspace root
      through the jailed file reader. The UTF-8 prefix that fits the remaining
      16 KiB `ModelInstructions` budget is appended to environment instructions.
      Server, local TUI and headless sessions include it independently of
      history and Helpers. Tests cover missing, invalid and linked files,
      rules above 8 KiB and truncation at UTF-8 boundaries.
- [x] Website Browser tab (`website/components/WebVmWorkspace.jsx`,
      `website/lib/vm/preview.js`, `website/i18n/*.json`, `globals.css`):
      - Browser-style address bar (default `http://localhost:8000/`) constrained
        by `client.config.allowedPorts`, Enter to navigate, and an icon refresh
        button; loading/error states.
      - Parent fetches entry HTML and same-port stylesheets (including
        `@import`/`url()`), classic scripts, images/srcset, fonts, audio,
        video, poster and tracks through the VM client with a 4-request pool,
        32-resource / 8 MiB per-page budget and response/framing-header checks.
        HTML is rewritten into a self-contained `srcdoc` document (blocked
        frames/objects/base/meta refresh/CSP meta removed, framing headers
        refused) and mounted only in `sandbox="allow-scripts"` with a
        restrictive CSP (`default-src 'none'`, inline script/style, data/blob
        media, `connect-src 'none'`, `frame-src 'none'`, `base-uri 'none'`).
      - Token-checked `postMessage` bridge supplies runtime `fetch` and
        `XMLHttpRequest` to the active guest port plus same-port link/GET-form
        navigation; external URLs are rejected, native host requests never
        occur and the sandboxed iframe remains opaque-origin.
      - All ten locales include the new Browser keys (`check:i18n`: 10
        locales, 140 keys each, markup balanced).
- [x] Image rebuilt (`scripts/webvm/build-p1.sh`):
      kernel `e8d1dfa1...` (cached, 1,597,952 B); rootfs 678,541 B
      `f23cfe001ea266b5e59b87b317f3bb0cf7628078f0445b907a854059113a257c`;
      base image 2,276,493 B; package 5,016,380 B
      `4dbc37de359a2082f3ff7d225a86a2b243180ddb082cfd3a4d4d16c719e07135`;
      agent 74,748 B `aab52389db6245e12d03de6577566032b6270cbb7f743c54a5c921ba41ed97a6`;
      build verifies rootfs contains `workspace/AGENTS.md`,
      `workspace/site/index.html`, `etc/httpd.conf`. Refreshed
      `website/vendor/webvm/{manifest.json,nxa-webvm-rootfs.cpio.gz}` (kernel
      unchanged; the vendor manifest keeps the release-filled package fields
      omitted). Publishing the new `nxa-i686-linux-musl` release asset and
      Vercel deployment were not performed here.
- [x] Validation:
      - `cargo fmt --all --check`; `cargo check -p nxa-server -p nxa-tui-local
        -p nxa-headless --locked --offline`; `cargo test -p nxa-bootstrap
        --locked --offline` (28/28).
      - `npm run check:i18n`; `npm run build` (Next 16.5.3 production static
        prerender); `npm run test:bridge` (18/18).
      - Chromium E2E against the rebuilt image verified default
        `/workspace/site/index.html` in the Browser tab (`window.origin ===
        "null"`, CSP meta, sandbox attr), then wrote a custom static page via
        the guest shell with linked CSS/classic JS/image and data JSON:
        computed CSS applied, linked script executed, `fetch` and XHR responses
        bridged (`application/json`), external fetch blocked, image inlined as
        data URL, meta refresh/CSP and external script stripped, link
        navigation to `/page2.html` updated the path field, zero host requests
        for guest asset paths and zero foreign requests, no page errors.
      - `scripts/webvm/spike-next-site.mjs` updated with Browser-tab
        assertions and passed all functional checks (security headers, SSR,
        locales, tabs, real WebVM, Web view, Settings scroll, Shell PTY, Save,
        reload, Browser preview, mobile overflow). The local run still reports
        the pre-existing `/_vercel/insights/script.js` 404 console errors from
        `@vercel/analytics` in non-Vercel previews, which trips its final
        pageErrors assertion.

## Open decisions / limits

- Sandbox Profile A (Bubblewrap 0.13.1) is selected; native nxa policy is
  unchanged.
- Network Bridge has Direct/Offline/fake-relay contracts; no real relay or
  guest WAN/DNS/TLS path yet. Browser Direct provider transport is implemented
  and deterministic-fixture tested; live browser-origin matrix now has a
  verified Kilo zero-key completion/tool path, while OVHcloud remains 429
  quota and Vireonix remains CORS blocked.
- Manifest provider origins now come from `nxa-config` at build time. Ordinary
  nxa provider/model/SSE/tool/consent changes require only nxa source plus a
  rebuilt i686 package/manifest; browser capabilities (`website/lib/vm/`,
  `website/lib/bridge/`), NXB1 protocol changes, checkpoint storage and
  browser-memory user keys still belong to website work.
- P2 Web authority is per-boot and never placed in URLs, logs, or host page
  state, but Shell and Web server currently share guest uid 1000, so a
  same-uid guest process could inspect the server environment; revisit
  cross-uid isolation in the P6 security review if needed.
- Browser peak memory/RSS, Firefox/Safari, mobile-device measurements,
  Vercel preview deployment and production cutover remain P5–P6. P4
  checkpoint generations pass in headless Chromium; P5 Next.js migration and
  Chromium preview pass (see P5 section).
