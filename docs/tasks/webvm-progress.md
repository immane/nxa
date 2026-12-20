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
  [webvm-guest-port-proxy.json](evidence/webvm-guest-port-proxy.json).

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
- `website/lib/vm/`: canonical `guest-channels.js`, `installer-protocol.js`,
  `worker.js`, `client.js`, `sandbox.js`, `guest-port-limits.js`.
- `website/demo/`: dedicated isolated guest-port preview shell (not the
  marketing page).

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
- [ ] Next P3 provider transport work (browser provider HTTP/SSE path and at
      least one verified zero-key interactive AI route).

### Guest-port proxy notes / limits

1. `guest-ports` is root-owned and baked into the image; changing it requires
   a rebuild and manifest update. Tests use a fixture-only rootfs variant
   (hash in evidence) with port 18080; production file has no ports.
2. Request bodies are unbuffered into memory up to 64 KiB in the guest agent;
   responses stream up to 1 MiB. WebSocket/Upgrade, arbitrary hostnames,
   arbitrary ports and methods outside GET/HEAD/POST are rejected.
3. The generic sandbox deliberately refuses responses with `X-Frame-Options`
   or `frame-ancestors`; the trusted nxa Web client must use its dedicated
   shell/transport adapter in P5 rather than bypassing those headers.
4. Worker v86 needs nested blob workers for its yield timer; deploy an
   appropriate worker/CSP policy in P5 and test cross-origin isolation there.
5. Demo shell fetches a runtime `/webvm/config.json`; the local spike server
   provides it. P5 must publish the manifest/asset config at the final site
   origin and keep the isolated demo shell separate from the marketing page
   and its security headers.

## P3 — next

1. Implement the provider transport boundary below Rust provider logic so
   request encoding, SSE parsing, tool calls, usage and retries stay in nxa;
   browser Direct path carries approved HTTP requests/SSE; Offline path rejects
   external calls explicitly.
2. Verify browser-origin policy and at least one zero-key interactive AI route
   from the real preview origin; ensure failed/uncertain POSTs are never
   replayed and credentials stay out of URLs, logs and snapshots.
3. Record the provider matrix (Vireonix, OVHcloud, DeepSeek, OpenAI, Anthropic,
   OpenRouter, OpenCode Go) with deterministic fixtures in CI and opt-in live
   calls; keep the optional relay interface unadvertised until deployed.

## Open decisions / limits

- Sandbox Profile A (Bubblewrap 0.13.1) is selected; native nxa policy is
  unchanged.
- Network Bridge has Direct/Offline/fake-relay contracts; no real relay or
  guest WAN/DNS/TLS path yet; no provider tests from a browser.
- P2 Web authority is per-boot and never placed in URLs, logs, or host page
  state, but Shell and Web server currently share guest uid 1000, so a
  same-uid guest process could inspect the server environment; revisit
  cross-uid isolation in the P6 security review if needed.
- Browser peak memory, Firefox/Safari, snapshots and persistence remain P4–P6.
