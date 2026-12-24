# Task 22T: TUI workspace onboarding

**Status: implemented and verified, 2026-12-24.** This macOS/Linux follow-up to
[Task 22](22-append-only-session-store.md) is included in the
[Task 23A baseline](23-unified-engine-and-platform-boundaries.md#order-and-handoff).

## Goal

Run `nxa` in a valid new directory and reach the interactive TUI without
opening the App first or editing `tui.json`. Use the same project ID and
history on subsequent launches and across clients sharing the catalog.

## Launch behavior

1. Resolve the effective tools root (normally the current directory) and
   validate the store/catalog pair. Use the canonical directory itself,
   including non-Git directories. Do not search parent directories, change
   the tools root or grant new permissions.
2. Reuse a unique catalog match or an explicit `shared_default_project`
   match. Never infer the reserved `default` project from the working directory.
   Reject ambiguous mappings and invalid catalogs.
3. For an unmapped workspace on interactive TUI startup, validate the project
   root and register it in the matching catalog using the folder name.
   Show a brief, non-blocking confirmation only when a project was added.
   If registration fails, report the cause without switching stores or
   silently dropping persistence.
4. Open managed history with the verified binding. Never reassign existing
   sessions to a newly created project.

## Implementation boundaries

- Carry onboarding intent from the TUI through both local and stdio launch
  paths to `nxa-bootstrap`. Keep the thin TUI independent of `nxa-session`.
  Direct Headless use, config checks, inspection, restore, migration and
  binding revalidation must not trigger automatic registration.
- Reuse `nxa-config` project validation and ID allocation. Coordinate catalog
  mutations across TUI and Server processes: lock, reload, recheck, update
  and publish atomically. A stale Server snapshot must not overwrite a TUI
  addition. Review the current 32-project limit and document capacity errors.
- Preserve IDs and history for unavailable directories. An unrelated missing
  directory must not block startup; an unavailable project must not become
  usable without validation. Keep malformed or conflicting entries fatal.
- Keep `ProjectMapping::resolve` side-effect free and preserve the v6 store
  format. Hand the launch behavior and regression tests to
  [23C](23-unified-engine-and-platform-boundaries.md#23c-shared-store-resolution).
  Windows integration remains with [22W](22w-windows-session-store.md).

## Acceptance

- With no preferences or catalog, start both TUI backends in a fresh non-Git
  directory. Reopen via a canonical path alias and verify one stable ID.
- Verify distinct directories have isolated history. Close the writer and
  resume from the App using the same catalog. Existing explicit `default`
  mappings and session ownership remain intact.
- Race two launches for the same and different roots, including a concurrent
  Server catalog edit. Verify no duplicates or lost updates.
- Remove an unrelated workspace and reopen a valid one. Exercise ambiguous
  mappings, invalid roots, a full catalog and failed writes. Verify no
  existing binding is reassigned and no read-only operation adds a project.
- Update the [quickstart](../../QUICKSTART.md), [session store contract](../contracts/04-session-store.md)
  and [configuration contract](../contracts/05-configuration.md). Follow the
  [testing guide](../testing.md); record macOS/Linux results, outstanding
  platform checks and the package size delta before 23A.

## Verification and 23A handoff

Verified the working tree against `739dee1` on 2026-12-24. Keep the existing
32-project and 32 KiB catalog bounds; raising them would require coordinating
all catalog readers. Missing roots retain their slots. The optional `next`
counter preserves ID allocation across removal of the highest project;
see the [configuration contract](../contracts/05-configuration.md#tui-only-session-source-preferences).
The v6 session format is unchanged.

- **macOS 26.3.1 arm64:** `cargo fmt --all --check`, all-target Clippy with
  `-D warnings`, and default-feature Nextest across `nxa-config`, `nxa-session`,
  `nxa-bootstrap`, `nxa-tui-local`, `nxa-headless`, `nxa-server`, `nxa-tui` and
  `nxa-cli` passed (1,329 passed, 13 skipped). Both standalone backends passed
  `stage3_parity.py`. All 12 migration tests passed with `NXA_SESSION_BINARY`.
- **Linux aarch64:** offline `rust:1.99-bookworm` container, network disabled
  except loopback. Config, Bootstrap and Session library suites passed (164
  passed, one ignored); `project` and `onboard` filters passed across Server,
  Headless and both TUI crates. `scripts/check-unix-sessions.py` passed.
- **Both platforms:** [workspace_onboarding.py](../../crates/nxa-tui/tests/workspace_onboarding.py)
  passed for in-process, stdio and multicall, including bare `nxa` without
  configuration. The desktop Server accepted a concurrent catalog edit,
  denied a foreign restore (409), then restored the TUI turn under its
  original project (200) without another provider request.
- **Packaging:** `scripts/package-macos-dmg.sh` used the same source location,
  toolchain, assets, esbuild 0.28.2, signing and compression for both builds.
  A temporary Swift VFS overlay hid a duplicate Command Line Tools
  `SwiftBridging` module declaration in both runs. `check-macos-dmg.sh`
  verified the mounted and copied App signatures, CLI, storage and PTY checks.

| Artifact (bytes) | `739dee1` | 22T | Delta |
| --- | ---: | ---: | ---: |
| Signed multicall | 4,394,464 | 4,410,944 | +16,480 |
| Final DMG | 1,454,638 | 1,462,318 | +7,680 |

The DMG is below 1,474,560 bytes. Capture a fresh baseline at 23A.
The App handoff used its Server interface, not a Finder/WebKit UI run.
Linux x86-64, a Linux release archive and minimum-version macOS acceptance
were not exercised. Windows remains in 22W.
