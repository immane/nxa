# Task 26W — Native Windows platform parity

**Status: Ready after [26M](26-final-core-boundary-and-freeze.md#after-the-freeze)
published the `0.7` beta (`v0.7.0-beta.0`).** This is follow-up platform work,
not a condition for releasing Task 26; 26WA and 26WB follow the published
beta before Task 27. Use [Task 16](16-windows-native-port.md) for Windows
implementation constraints, native test cases and stable-release criteria.

## Development order

Work through one stage at a time. Each row describes the evidence needed
before moving to the next task.

| Task | Handoff |
| --- | --- |
| 26M | Publish the restricted Windows Beta and record its capability limits. |
| 26WA → 26WB | Edit an existing NTFS checkout, run checks, fix a failure and rerun them before starting Task 27. |
| [27](27-external-extension-host-and-ecosystem.md#task-27--production-extension-host) | Validate the production host lifecycle and isolation before 26WC. |
| 26WC | Verify standalone workflows across eligible Windows frontends before Task 28. |
| [28](27-external-extension-host-and-ecosystem.md#task-28--developer-apis-and-shared-services) | Provide the SDK, host fixtures and distribution profiles for 26WD. |
| 26WD | Run the production host and an SDK consumer on native Windows before Task 29. |
| [29](29-external-feature-parity.md#29c--compatibility-and-completion-gate) | Verify applicable first-party workflows on macOS, Linux and Windows before Task 30. |

Keep Windows mechanics in `nxa-windows` and shared changes limited to
platform selection and wiring. Preserve tool schemas, approval scopes,
configuration, revision-6 sessions and peer/stdio semantics. Verify new
Windows builds separately from the immutable Task 26 artifacts. Follow the
[freeze exception process](26-final-core-boundary-and-freeze.md#after-the-freeze)
for missing primitives. Extensions must use public contracts.

## 26WA — Edit existing projects

- [ ] Align search, creation, existing-file edits and `host_patch` across
  eligible local tool surfaces. Keep read-only and denied operations blocked.
- [ ] Resolve the [NTFS replacement failures](../../packaging/windows/README.md).
  Verify DACL and metadata preservation on native NTFS, including the three
  opt-in replacement controls. Reject unsafe paths and stale targets.
- [ ] Apply a multi-file edit in an existing checkout, inspect the diff and
  verify that denied or failed replacements leave the affected file intact.

## 26WB — Run and repair

- [ ] Complete interactive desktop, WebView2, tray and real MXC acceptance.
  Test Strict, Development and operator-selected Unrestricted separately.
  Verify approvals and refusal when required isolation is unavailable.
- [ ] Exercise PowerShell, Git and a native build/test tool. Verify output
  limits, timeouts, cancellation and process-tree cleanup.
- [ ] From the packaged desktop and TUI, reproduce a failing check, edit the
  existing source and rerun the check successfully without moving to WSL.

## 26WC — Standalone frontend parity

- [ ] Compare Desktop/Web, Server, TUI and scripted Headless with their
  equivalent Unix surfaces. Verify capability reporting, configuration,
  session restore, tool access and denial for each supported mode.
- [ ] Verify eligible background processes can be inspected, stopped and
  cleaned up. Keep the standalone responsibilities in the
  [29B matrix](29-external-feature-parity.md#29b--restore-the-first-party-packages);
  leave external workflows to Task 29 rather than porting them twice.

## 26WD — Production host integration

- [ ] Verify peer/stdio negotiation, scoped grants, Windows paths and process
  startup using the Task 27 host and Task 28 Rust SDK outside the checkout.
- [ ] Exercise denial, revocation, disconnect, crash and shutdown. Verify
  cleanup, isolation of other clients and standalone use after host removal.
- [ ] Resolve host-free and host-enabled Windows profiles against the same
  compatible Windows binary. Pass the digest, prerequisites, capability
  matrix and native test results to Task 29.

Record each stage's Windows build, artifact digest, tested surfaces and
remaining restrictions. Synthetic CI alone does not establish native or
interactive acceptance. Windows stable qualification, including object-aware
isolation, remains a separate Task 16 decision. Keep the Beta label until it
passes; stable promotion is not required for Tasks 27–30.
