# Extensions

Optional SDKs, application extensions and first-party execution components
for nxa. Installation and activation are explicit.

## Layout

- [`apps/container/`](apps/container/README.md) — gateway and workload image
  recipes, policy checks and packaging for the trusted Container companion. The
  Rust implementation lives in [`nxa-container`](../crates/nxa-container).
  Release builds still include the integrated backend; the companion is opt-in.
- [`reference-host/`](reference-host/README.md) — independent standard-library
  reference peer and deterministic fixtures for Task 26J's dedicated runtime
  profile. It is a test host, not the Task 27 production host.
- [`apps/goal/`](apps/goal/README.md) — reference Goal host and policy,
  deterministic evidence/verifier helpers, pinned local distribution and Node
  tests. This is the reference application for
  [design 17](../docs/design/17-extensibility.md).
- [`protocol/`](protocol/) — language-neutral closed protocol contract:
  `v1.schema.json` (revision 1) and conformance/wire fixtures.
  The separate [peer v2 candidate](../docs/contracts/08-peer-negotiation.md)
  has an experimental Unix transport check; SDKs continue to use v1.
- [`sdk/typescript/`](sdk/typescript/README.md) — TypeScript SDK for private
  stdio child sessions and browser-compatible scoped HTTP/SSE.
- [`sdk/python/`](sdk/python/README.md) — dependency-free Python SDK for private
  stdio child sessions and scoped HTTP/SSE.
- [`sdk/rust/`](sdk/rust/README.md) — Rust client for private Headless
  sessions and scoped HTTP/SSE with a caller-provided transport.

The Rust host side of scoped extension control lives in the
[`nxa-extensions`](../crates/nxa-extensions) crate and the opt-in Server adapter.

## Trust boundary

- The Container backend manages Docker resources through a private host
  protocol. It is not a model-callable plugin or an extension-control client.
- Application extensions are separate from command-tool manifests in
  [`plugins/`](../plugins/README.md).
- No extension control plane is enabled by a CLI flag, configuration value, or
  model tool. A trusted host installs it explicitly; `nxa-headless` keeps its
  v1 stdio profile without the server scoped adapter.
- Extension clients receive opaque scoped grants and projected observations;
  they never receive the operator bearer or an approval surface.
- The reference Goal host is trusted local operator-side code, not a sandbox for
  hostile code. Third-party activation and automatic installation remain
  disabled. SDK packages do not depend on applications under `apps/`.

See the [extensibility design](../docs/design/17-extensibility.md),
[control contract](../docs/contracts/07-extension-control.md),
[task record](../docs/tasks/20-extensibility.md), and per-language READMEs.
