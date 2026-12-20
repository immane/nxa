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
- Evidence: P0 [webvm-p0.json](evidence/webvm-p0.json), P1
  [webvm-p1.json](evidence/webvm-p1.json).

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
  hostname, motd, build-id), `installer/` C sources.
- `scripts/webvm/`: `build-p1.sh`, `build-p1-inner.sh`, `write-manifest.py`,
  `installer_protocol.py`, `installer-protocol.mjs`, `test-installer.py`,
  `smoke-guest.py` (QEMU), `spike-v86.mjs` (browser).
- `website/lib/bridge/`: Direct/Offline/fake-relay contracts + 18 tests.

Generated ignored artifacts: `dist/webvm/` (`manifest.json`,
`nxa-webvm-bzImage`, `nxa-webvm-rootfs.cpio.gz`, `nxa-i686-linux-musl`,
`nxa-webvm-install`, `cache/`).

## P2 — next

1. Replace the serial console-only interaction with dedicated TUI/Shell PTYs
   and a typed channel; evaluate xterm.js; preserve PTYs across view switches.
2. Add the local authenticated nxa Web inner channel for the trusted Web client
   shell without weakening native `X-Frame-Options: DENY` / `frame-ancestors`.
3. Verify real nxa model-driven tool execution and `host_exec` inside the guest
   (Bubblewrap direct tests already pass).
4. Repeat P1 checks after adding PTY/Web channels; extend evidence.

## Open decisions / limits

- Sandbox Profile A (Bubblewrap 0.13.1) is selected; native nxa policy is
  unchanged.
- Network Bridge has Direct/Offline/fake-relay contracts; no real relay or
  guest WAN/DNS/TLS path yet; no provider tests from a browser.
- Browser peak memory, Firefox/Safari, snapshots and persistence remain P4–P6.
