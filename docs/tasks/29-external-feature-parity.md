# Task 29: Restore externalized features

**Status: Planned after [Tasks 27–28](27-external-extension-host-and-ecosystem.md)
and [26WD](26w-windows-platform-parity.md#26wd--production-host-integration).**
Restore all functionality moved out of the integrated package during
[Task 26](26-final-core-boundary-and-freeze.md). Finish this work before
starting Task 30 or any later feature. Ship optional first-party packages
against unchanged published binaries for each target, using the production host and the
[Rust SDK](../../extensions/sdk/rust/README.md) by default.

## macOS distribution

Offer two DMGs. Build the core once per version and architecture. Package
selection changes what ships alongside it, never its compiled features.
Use the shared [distribution profiles](27-external-extension-host-and-ecosystem.md#distribution-profiles)
for Core and Standard. Publish both resolved manifests with the release so
the bundled package selection can be audited independently of the core.

| Edition | First release | Contents | Size gate |
| --- | --- | --- | --- |
| NXA Core | Task 26 (`0.7` beta) | Standalone CLI, TUI, Web, desktop, Server and Headless; no required Extension Host | Signed macOS arm64 DMG below 1,474,560 bytes |
| NXA Standard | Task 29, recommended for users who want the restored workflows | Same signed core executable plus the production host and all applicable first-party packages from 29B | Measure and publish separately; no floppy limit |

Standard users drag the app to Applications and launch it. No separate host
setup, package installation or first-run download is required for the bundled
components. Check external prerequisites such as Docker and request authority
when the user selects a feature. Bundling never grants execution privileges.

Proposed layout inside the Standard app, extending the
[current macOS packager](../../scripts/package-macos-dmg.sh):

```text
Contents/
  MacOS/nxa                   desktop launcher
  Resources/nxa               unchanged signed Core executable
  Resources/extensions/       versioned package manifest and read-only data
  Helpers/                    Extension Host, extension executables and backends
```

- Pin package identities, versions, compatible protocol revisions, entry
  points and digests in the signed distribution. Sign nested code before
  sealing the outer app. Verify the core digest again after packaging.
- Treat bundled packages as a read-only baseline. Prefer a user-installed
  update only after checking publisher, identity, signature, compatibility
  and grants. Keep settings and state in user storage. Removing an update
  restores the compatible bundled version; disabling or revoking a package
  must not reactivate it through fallback. Never silently replace a trusted
  backend or switch execution to a less isolated environment.
- Measure separate Rust helpers against a shared multicall executable for
  ordinary first-party extensions. Share code only if it saves space while
  preserving per-extension process isolation and grants. Package trusted
  backends separately.

## Rust-first migration

Prefer moving tested Rust code over reimplementing it. Task 26 identifies
the source and protocol requirements; Task 28 supplies the public SDK surface.

1. Move reusable algorithms, role definitions, parsers, fixtures and tests
   into their external package. Keep one maintained implementation. Extract a
   small independent library only when multiple consumers actually share it.
2. Replace direct runtime calls with a thin Rust SDK adapter. Keep private
   runtime types, storage handles, credentials and authorization decisions
   inside NXA. Build and test outside the core workspace.
3. Reuse the Container companion implementation through its trusted backend
   contract. Use the SDK for authorized host interactions, not as a substitute
   for backend isolation. Keep data as data and reuse existing client code
   for rendering where porting to Rust would discard working implementations.
4. Record reused modules, rewritten boundaries and reasons for any non-Rust
   implementation in the parity results. Run the original behavior cases
   against both the baseline and the external package.

## 29B — Restore the first-party packages

Replay the [29A baseline](evidence/29a-baseline.md) captured for
[Task 26](26-final-core-boundary-and-freeze.md#29a--establish-the-baseline-before-extraction).
A retained feature needs a regression check,
not a second implementation. Restore existing behavior first; new capabilities
such as agent teams, a marketplace and additional backends have later owners.
Container is omitted from default `0.7` beta packages as recorded in Task 26;
restore its supported first-party delivery here while retaining the explicit
core feature and tests.

| Package or feature | External delivery | Standalone or trusted responsibility |
| --- | --- | --- |
| Container | Docker allocation, images, gateway, workspace I/O, execution and teardown through a trusted backend | Local execution, backend admission, cancellation and policy. Never substitute local execution for unavailable isolation. |
| Helpers | Explore, Propose and Edit roles, prompts and workflows | Child lifecycle, budgets, ownership, proposal validation and explicit edit authority |
| `/btw` | Scoped side question and ephemeral reply | Model limits and context access; no tools, history mutation or interference with the main run |
| Plugin management | Import, catalog, enable/disable and migration of existing registrations | Standalone tool loading, final schema validation, sandbox, grants and revocation |
| Provider presets | Independently updated recommendation data | Manual configuration, destination checks and credential binding |
| Free (Auto) | Dynamic catalog discovery and selection beyond the built-in route | Working minimal entry, consent, trusted anonymous destinations and key isolation |
| Skills | Advanced discovery, selection and management | Basic local Skills and bounded instruction loading |
| Context | Advanced compaction strategies and summary proposals | Default compaction, token limits, evidence preservation, tool pairing and recovery |
| Background work | Automatic collection, notifications and follow-up policies | Process supervision, explicit inspection, cancellation, basic Queue/Steer and delivery receipts |

Restore any removed wizard steps, math rendering or syntax highlighting as
separate configuration or client components **only if** Task 26 measurements
justify extraction. Keep basic file previews, TUI diagnostics and all bundled
clients usable. Preserve existing user entry points where possible; test any
replacement command or client surface now rather than waiting for Task 36.

## 29C — Compatibility and completion gate

- [ ] Build and test Core and Standard packages on native Linux and Windows.
  Pin the same core digest within each target's pair. Use the compatible
  Windows build verified in 26WD, not the restricted Task 26 Beta. Verify
  clean installation, activation, rollback and standalone recovery. Hand
  manifests, prerequisites and size reports to Task 36 for public distribution.
- [ ] Compare macOS, Linux and Windows by workflow, frontend and permission
  mode. Use 29A for behavior and 26W for newly supported Windows surfaces.
  Verify applicable first-party workflows and explicit denials. Test Container
  separately on validated configurations. Windows stable promotion is independent.

- [ ] Mount both DMGs and verify signatures and matching signed core digests
  against the Task 26 release. Report each image's download and installed
  sizes, startup and memory separately. Confirm the Core limit independently.
- [ ] On a clean Mac, install Standard from the DMG and exercise bundled
  features without a registry or checkout. Verify on-demand startup, missing
  prerequisites and host failure. Test a user update, rollback and disable;
  verify the signed bundle is unchanged and grants remain scoped.
- [ ] Match every extracted or split baseline case to a released package,
  version, installation path and passing result on each supported surface.
  Record retained cases and any differences in activation or presentation.
- [ ] Verify clean install and upgrade from existing settings and catalogs.
  Preserve user data without silently granting new authority. Document how
  to recover the previous workflow, roll back and uninstall each package.
- [ ] Exercise denial, missing dependencies, disconnect, revocation and
  cancellation. Verify cleanup, no duplicate effects and no privilege fallback.
- [ ] Test packages individually and together against the published binary
  digest. Remove them and rerun the standalone workflows. Report download,
  installed size, startup and memory costs separately from the integrated DMG.
- [ ] Close every parity gap before Task 30. A missing protocol capability
  blocks completion and follows the [freeze exception process](26-final-core-boundary-and-freeze.md#after-the-freeze).
  A prototype, a future roadmap entry or a private core patch does not count.
