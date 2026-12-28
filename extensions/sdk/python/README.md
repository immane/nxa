# Python SDK

Dependency-free Python client SDK for the experimental NXA extension protocol.
It uses only the Python standard library and lives outside the Rust release
packages.

## Layout

- `sdk/nxa_sdk/protocol.py` — v1 stdio frame validation, observations, result
  types, and `collect`/`confirm` helpers.
- `sdk/nxa_sdk/validate.py` — strict revision-1 scoped HTTP/SSE schema
  validation and duplicate-key-rejecting JSON parsing.
- `sdk/nxa_sdk/stdio.py` — private `nxa headless --stdio` child adapter with
  the read-only capability handshake and bounded cleanup.
- `sdk/nxa_sdk/http.py` — browser-safe-style scoped HTTP/SSE client for the
  opt-in Server extension adapter.
- `sdk/nxa_sdk/protocol_schema.py` — generated schema snapshot; regenerate
  with `python3 -B extensions/sdk/python/scripts/generate_schema.py`.

The canonical contract is [`../../protocol/v1.schema.json`](../../protocol/v1.schema.json)
with fixtures under [`../../protocol/fixtures/`](../../protocol/fixtures/). The
TypeScript SDK lives in
[`../typescript/`](../typescript/README.md), and the reference Goal host lives
in [`../../apps/goal/`](../../apps/goal/README.md).

## Run offline tests

From the repository root:

```sh
PYTHONPATH=extensions/sdk/python/sdk python3 -B -m unittest discover -s extensions/sdk/python/tests -p 'test_*.py' -v
python3 -B extensions/sdk/python/scripts/generate_schema.py --check
```

No third-party Python packages, network service, or live credentials are
required. The SDK tests read the canonical schema and conformance fixtures
directly.

## Stdio usage

```python
from nxa_sdk import Launch, with_session

launch = Launch(
    binary="/Applications/nxa.app/Contents/Resources/nxa",
    config="/absolute/path/to/config.json",
    model="your-configured-model-id",
    root="/absolute/path/to/empty-workspace",
)

def use(session):
    result = session.run(
        "request-1",
        "Answer the read-only question.",
        lambda event: print(event),
        timeout=60,
    )
    print(result.outcome, result.text)

with_session(launch, use, timeout=120)
```

`with_session` enforces the documented `submit-read-only` capability, creates
one session with Helpers disabled, and always cleans up the child process. A
single session permits one in-flight run at a time; ambiguous failures are
never retried automatically.

## Scoped HTTP/SSE usage

```python
import os
from nxa_sdk import HttpClient

client = HttpClient(
    "http://127.0.0.1:8471/",
    grant=os.environ["NXA_EXTENSION_GRANT"],
    installation=os.environ["NXA_EXTENSION_INSTALLATION"],
)
client.discover()
created = client.create_session({"provider": "mock", "model": "m"}, "create-1")
```

The client sends only `X-NXA-Grant`, `X-NXA-Installation`, and mutation
`X-NXA-Operation` headers. It never sends an operator bearer credential, does
not follow redirects, checks advertised capabilities before operations, and
exposes no approval method. The scoped HTTP adapter is only available when a
trusted Rust host installs it explicitly; a stock CLI server does not enable
it.

## Trust boundary

The Python SDK is experimental and optional. It is not bundled into the
macOS/Windows/Linux release archives, does not perform automatic installation,
and does not provide a sandbox for third-party code. See
[design 17](../../../docs/design/17-extensibility.md) and
[contract 07](../../../docs/contracts/07-extension-control.md).
