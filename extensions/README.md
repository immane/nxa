# Extensions

Optional SDKs, application extensions and first-party execution components
for nxa. Installation and activation are explicit.

## Layout

- [`container/`](container/README.md) — gateway and workload image recipes,
  policy checks and packaging for the trusted Container companion. The Rust
  implementation lives in [`nxa-container`](../crates/nxa-container). Release
  builds still include the integrated backend; the companion is opt-in.
- [`protocol/`](protocol/) — language-neutral closed protocol contract:
  `v1.schema.json` (revision 1) and conformance/wire fixtures.
- [`typescript/`](typescript/README.md) — TypeScript SDK, reference Goal host and
  policy, deterministic evidence/verifier helpers, and Node tests. This is the
  reference implementation for [design 17](../docs/design/17-extensibility.md).
- [`python/`](python/README.md) — dependency-free Python SDK for private
  stdio child sessions and scoped HTTP/SSE.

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
  disabled.

See the [extensibility design](../docs/design/17-extensibility.md),
[control contract](../docs/contracts/07-extension-control.md),
[task record](../docs/tasks/20-extensibility.md), and per-language READMEs.
