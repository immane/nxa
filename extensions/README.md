# Extensions

Optional, experimental application-level extension support for nxa. Nothing in
this directory is discovered automatically, loaded by the standard runtime, or
bundled into the release packages.

## Layout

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
