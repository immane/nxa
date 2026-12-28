# TypeScript SDK

Experimental, dependency-free TypeScript SDK for the documented NXA extension
protocol. It uses only Node or browser built-ins and does not depend on the
applications under [`../../apps/`](../../apps/). It is independent of
command-tool manifests in `plugins/`. Nothing discovers it at NXA startup.

The shared protocol contract is [`../../protocol/`](../../protocol/), the
dependency-free Python SDK is in [`../python/`](../python/README.md), and the
reference Goal host is in [`../../apps/goal/`](../../apps/goal/README.md).

## Layout

- `protocol.mts` — v1 stdio frame validation, observations, result types, and
  `collect`/`confirm` helpers.
- `stdio.mts` — private `nxa headless --stdio` child adapter with the read-only
  capability handshake and bounded cleanup.
- `http.mts` — browser-compatible fetch/SSE adapter with no Node imports and no
  operator bearer access; it requires validated discovery before operations and
  exposes create, submit, snapshot, cancel, queue, steer, explicit restore and
  scoped projected SSE observation/usage through the closed `run.observe`
  capability, rejecting any operation whose feature is not advertised. Trusted
  human decisions stay on the operator interface.
- `validate.mts` — strict revision-1 scoped HTTP/SSE schema validation and
  duplicate-key-rejecting JSON parsing.
- `protocol.generated.mts` — generated schema snapshot; regenerate with
  `node extensions/sdk/typescript/scripts/generate-types.mjs` after schema
  changes.

The shared [`../../protocol/v1.schema.json`](../../protocol/v1.schema.json) is
the revision-1 schema for stdio v1 discovery/one-run envelopes and the
experimental scoped HTTP adapter;
[`../../protocol/fixtures/v1-conformance.json`](../../protocol/fixtures/v1-conformance.json)
and `tests/conformance.test.mts` pin malformed, legacy, additive and golden wire
fixtures. Closed scoped requests reject unknown fields; descriptive response
and wire fields are tolerated per
[contract 07](../../../docs/contracts/07-extension-control.md) section 6.
`scripts/generate-types.mjs` deterministically produces
`protocol.generated.mts`.

## Run offline tests

POSIX reference host, tested on macOS arm64 with Node 22.23.1. No npm install,
package publishing, live credentials or network service required. From the
repository root, run sequentially:

```sh
node --test extensions/sdk/typescript/tests/*.test.mts
node extensions/sdk/typescript/scripts/generate-types.mjs --check
```

`tests/protocol.test.mts` reads the Rust wire fixtures under
`crates/nxa-wire/tests/fixtures/`. If TypeScript and Node types are already
available, check with:

```sh
tsc --noEmit --strict --target es2022 --module nodenext --allowImportingTsExtensions --types node extensions/sdk/typescript/*.mts extensions/sdk/typescript/tests/*.mts
```

## Trust boundary

The TypeScript SDK is experimental and optional. It is not bundled into the
macOS/Windows/Linux release archives, does not perform automatic installation,
and does not provide a sandbox for third-party code. See
[design 17](../../../docs/design/17-extensibility.md) and
[contract 07](../../../docs/contracts/07-extension-control.md).
