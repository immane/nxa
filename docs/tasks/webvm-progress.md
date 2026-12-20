# WebVM implementation progress

Plan: [Browser Linux demo](../design/19-browser-linux-demo.md). No relay is
deployed, no production deployment was changed, and no native nxa sandbox
policy was changed. Maintenance rule: update this file after each phase so
another model can resume without reading the whole session.

## Environment

- Host: macOS arm64, Docker 29.10.1 with linux/amd64 and linux/386 execution.
- Builder image: `packaging/webvm/builder.Dockerfile`
  (`nxa-webvm-builder:p0` for builds, `nxa-webvm-tools:p0` adds QEMU).
- Rust: 1.99.0, profile `release-linux-package`, locked dependencies.
- Linux: Buildroot 2026.08.3 configuration in `packaging/webvm/`; Linux
  6.18.7, BusyBox 1.38.0 static i386 for the P0 spike.
- Browser check: v86 0.5.494, Playwright Chromium 160 on macOS arm64.
- Evidence: [webvm-p0.json](evidence/webvm-p0.json).

## P0 — complete (2026-12-20)

- [x] Bridge contract in `website/lib/bridge/`: versioned handshake, bounded
      frames, error codes, Direct provider path, Offline mode and a fake relay.
      `npm run test:bridge --prefix website` passes 18 fixtures.
- [x] Cross-compile the complete `nxa` CLI on Linux for
      `i686-unknown-linux-gnu` and `i686-unknown-linux-musl`.
  - musl: ELF 32-bit static, 4,995,900 bytes, runs in the guest.
  - gnu: ELF 32-bit PIE, 5,262,520 bytes, compiles; runtime not tested in the
    minimal guest because it needs libc, libm and libgcc_s.
- [x] Boot a real i686 Linux guest under QEMU and verify CLI, `vi`, server,
      embedded Web client and TUI.
- [x] Verify the same image and commands in v86 under headless Chromium.
- [x] Record image sizes, hashes, findings and P0 limitations.

### P0 measurements

| Artifact | Bytes | Notes |
| --- | ---: | --- |
| `bzImage` | 1,569,280 | Linux 6.18.7, `release-linux-package`-like size config |
| `rootfs-base.cpio.gz` | 1,051,555 | BusyBox + overlay, no nxa |
| Base Linux image | **2,620,835** | 2.50 MiB, below the 10,000,000-byte gate |
| `rootfs.cpio.gz` with nxa | 3,433,602 | spike installed nxa directly |
| Base + nxa spike | 5,002,882 | P1 will install nxa separately |
| `nxa-i686-musl` | 4,995,900 | static, stripped |
| `nxa-i686-gnu` | 5,262,520 | dynamic, not run in guest |

P0 test results:

- QEMU: boot marker 4.2 s; full scripted check 12.6 s.
- v86 in Playwright Chromium: boot marker 1.8 s; full scripted check 9.3 s.
- Both passed `uname -m` = `i686`, `nxa -V` = `0.5.1-beta.2`,
  `nxa --help`, `vi` insert + `:wq` save, `nxa server --port 0 --tools fake`
  on loopback, `GET /health` = `ok`, embedded page 57,550 bytes, TUI
  onboarding frame rendered and Ctrl-C returned to the shell.

### P0 findings / pitfalls

1. **Kernel config:** `CONFIG_POSIX_TIMERS=y` and
   `CONFIG_COMPAT_32BIT_TIME=y` are required. With tinyconfig defaults, the
   static i686 musl time syscalls return `ENOSYS`; `std::thread::sleep` then
   panics in Rust std (`clock_nanosleep` assertion) and the TUI aborts.
   Loopback also needs `ifconfig lo ... up` in `/etc/init.d/rcS`.
2. **v86 memory:** 64 MiB fails with `RangeError: offset is out of bounds` in
   v86's bzImage loader; 128 MiB works. The 64 MiB QEMU run works because it
   does not use v86's loader placement.
3. **Serial terminal:** BusyBox `vi` queries cursor position if the tty has no
   window size. Set `stty rows 24 cols 80`; tests that strip ANSI and emulate
   DSR (`ESC[6n` → `ESC[1;1R`) work reliably.
4. **Buildroot under amd64 emulation:** its internal GCC toolchain did not
   finish in 30 minutes; the P0 image was built with the cross compiler
   already in the builder (kernel `make O=... ARCH=x86 CROSS_COMPILE=i686-linux-gnu-`
   and static BusyBox). `packaging/webvm/nxa_x86_defconfig` still describes
   the full Buildroot route for P1; do not assume it has completed. Use an
   external prebuilt i686 musl toolchain or a native x86_64 builder and record
   the selected toolchain.
5. **Reproducibility gap:** the kernel/BusyBox Bash commands used to build the
   P0 image are not yet packaged in one script. `scripts/webvm/assemble-rootfs.sh`
   assembles a given BusyBox build and nxa binary into a gzipped initramfs;
   P1 must add pinned downloads/checksums and an installer.

### Current files

- `packaging/webvm/`: builder Dockerfile, Buildroot defconfig, kernel config,
  BusyBox fragment, rootfs overlay (`etc/init.d/rcS` sets loopback and mounts
  tmpfs/devpts), assembly script.
- `scripts/webvm/smoke-guest.py`: QEMU serial harness with ANSI stripping,
  DSR reply and real command assertions.
- `scripts/webvm/spike-v86.mjs`: local HTTP fixture serving v86, firmware and
  the image; drives the browser and records serial output.
- `website/lib/bridge/`: protocol, direct, offline, fake relay and tests.

Generated files (ignored): `dist/webvm/nxa-i686-{musl,gnu}`. Temp build tree
used for P0: `/var/folders/.../T/nxa-webvm-build/` (kbuild2, busybox-1.38.0,
v86 package, firmware, rootfs, image, qemu.log, v86-out). Recreate it from the
configs; do not rely on the temp path surviving.

## P1 — next

1. Turn the P0 build into a reproducible script with pinned toolchain/kernel/
   BusyBox downloads, checksums and a manifest; make Buildroot finish or use a
   documented external toolchain.
2. Add the boot-time install channel: verified package transfer to `/usr/bin/nxa`,
   atomic replacement, build-id check, no network installer shell.
3. Measure `bwrap` profile A size and functionality; only if it fails, assess
   the WebVM-only profile B without changing native policy.
4. Repeat QEMU and v86 smoke after installing nxa through the new path.
5. Record image size, checksums and failure cases in evidence.

## Open decisions / limits

- Sandbox profile A vs B remains **undecided**; do not add an unsandboxed native
  fallback.
- Network Bridge has only Direct/Offline/fake-relay contracts; no real relay or
  guest WAN/DNS/TLS path yet. No provider tests have been run from a browser.
- Browser peak memory, guest RSS, key echo latency, Firefox/Safari, snapshots,
  Web inner channel and multi-view PTYs remain for P2–P6.
