# Task 29: Restore externalized features

**Status: Planned. First priority after [Tasks 27–28](27-external-extension-host-and-ecosystem.md).**
Restore all functionality moved out of the integrated package during
[Task 26](26-final-core-boundary-and-freeze.md). Finish this work before
starting Task 30 or any later feature. Ship optional first-party packages
against the unchanged `0.7.0` binary, using the production host and the
[Rust SDK](../../extensions/sdk/rust/README.md) by default.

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

## 29A — Establish the baseline before extraction

Task 26 records the last working build, supported platforms and clients,
entry points, configuration, grants, observable results, failure cases and
reproducible tests for each candidate. Record whether each part stayed built
in, moved out or was split. Include any additional removals discovered during
size recovery. Prove each required external operation before freezing.

Task 29 replays those cases. A retained feature needs a regression check,
not a second implementation. Restore existing behavior first; new capabilities
such as agent teams, a marketplace and additional backends have later owners.

## 29B — Restore the first-party packages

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
