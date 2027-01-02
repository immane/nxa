# Security and Trust Boundaries

Status: Design and implemented boundaries for the `0.7` beta. Host authorization is implemented; `host_exec` uses the platform sandbox backend in Strict/Development and the explicit native adapter only in operator-selected Unrestricted (C3 removes the configured bearer variable). This is not a general untrusted-plugin boundary.

## Trust Model

The first implementation may run trusted built-in code and external plugins explicitly enabled by the user. Built-in tools run inside the host trust boundary. External plugins normally retain the OS privileges of the launching user, even if they communicate through a narrow protocol.

Repository content, model output, tool results, plugin descriptions, and retrieved data are not authority to grant permissions. They must not change the task, approved resource scope, or host policy through embedded instructions.

## Host Authorization

The runtime owns policy enforcement for every frontend and executor. Check the tool identity, validated arguments, resource scope, effective policy, and approval state before dispatch.

Approvals bind to a run, call, implementation/schema identity, exact arguments, and relevant scope. Denial, expiry, cancellation, configuration revocation, or a changed implementation invalidates the grant. An approval must not silently become permission for a different call.

Classify file mutation, command execution, network access, and other high-impact operations conservatively. Tool annotations are hints; they cannot prove that arbitrary plugin code or shell commands are read-only or idempotent.

## Accepted Default Policy

Real tools default to **development mode**. Reads, listings, searches, writes, patches, and sandboxed argv execution within the configured project and `/tmp` (including the canonical platform process-temp directory) are automatic. File tools require approval for other paths. Exec reads broadly from non-protected locations; its internal reads do not prompt. Writes remain OS-restricted to the project/temp roots plus a declared, approved external `write_dir`. Merely starting a command in the project never grants arbitrary writes. Tool networking defaults to enabled; `--network disabled` or operational `tools.network_access: false` preserves offline tool execution independently of provider networking. See [network access](16-tool-network-access.md) for the changed default and backend-specific limits.

**Strict mode** (`--strict-tools`) preserves project-jailed automatic reads/listings/searches plus the bounded, session-local `host_archive` reader, with per-call confirmation for mutations and exec and narrower exec reads. `host_archive` is available only with a durable session store and automatic-read policy; it accepts an opaque call reference, never a host path, and never re-executes the original tool. Test-only scripted wiring retains its strict policy. Server real tools (`--tools real`) default to development. The default `--tools none` disables workspace tools and the project catalog, exposes no workspace path, and never substitutes simulated tools or grants access to the current directory. Legacy `fake` settings and `--tools fake` are rejected with guidance to use `none`. Production builds omit simulated tools, providers, and canned responses; test doubles remain behind test-only build boundaries.

External development approvals offer allow once, allow the displayed directory for this session, or deny. Directory grants include read/write access to descendants and can be reused by exec only when its `write_dir` explicitly names an authorized directory. They are runtime-owned, bound to the live notice, limited to 64 directories per session / 128 sessions per runtime, and never persisted or restored. A grant cannot override protected paths or read-only agent mode. Root-wide session grants are not offered. A read-only run never executes writes, patches, or exec, even where development policy would otherwise auto-approve them.

**Recorded follow-up (2026-12-25):** The [tool call failure diagnosis](../review/TOOL_CALL_FAILURE_ANALYSIS_2026-12-25.md) found repeated model attempts to call `host_exec` and mutation tools during read-only runs: 56 denied calls across 12 of 29 sampled sessions. This is a model-visible tool-availability gap, not a reason to relax dispatch enforcement. A later change may filter immutable tool definitions per run access mode or add a stronger read-only notice, while preserving deny-at-dispatch as the security boundary. No behavior change is made by this record.

The loopback server includes `session_directory` in approval JSON (`null` when unavailable). `POST /sessions/{session}/runs/{run}/approve` accepts the existing `approval` and `call` identities plus optional `scope`: `once` (default) or `session-directory`. It accepts no client-selected directory; the runtime resolves the offered directory from the pending call. Stale, consumed, cancelled, or changed targets cannot create a directory grant.

## Local tool permission modes

[Task 26](../tasks/26-final-core-boundary-and-freeze.md) shipped this interface in the `0.7`
beta (`0.7.0-beta.0`). It is not available in `0.6.x`. CLI, TUI, Web, desktop,
Server and Headless share one runtime policy for enabled local tools; the
Windows Beta remains Strict-only and refuses explicit Development/Unrestricted
selections as recorded in [Task 26](../tasks/26-final-core-boundary-and-freeze.md).

| `--permission-mode` / `tools.permission_mode` | File access and approvals | Command execution |
| --- | --- | --- |
| `strict` | Project-scoped reads; approve each mutation and command | Required OS sandbox with narrow reads and project-only writes |
| `development` | Automatic project/temp access; approve additional file scopes | Required OS sandbox with broader reads and scoped writes |
| `unrestricted` | Any path the OS user can access, including sensitive paths; no tool approvals | Native execution in any accessible directory; inherited environment except the configured operator bearer variable (C3), and OS-permitted networking |

Keep Development as the default where real tools already default to it.
Preserve `--strict-tools` as a Strict alias and reject conflicting explicit
mode selections. Selecting a mode does not enable disabled tools.

Only the operator may explicitly select Unrestricted through trusted startup
arguments or configuration. Never infer it from VM detection, missing sandbox
components, restored history, workspace content, model output or peer requests.
Strict and Development retain their existing sandbox and network policies.

In Unrestricted, the operator supplies isolation outside NXA, for example
with a dedicated Linux guest under v86 or VMware, or an SBX environment.
NXA skips sandbox probes and imposes no project jail, protected-path filter,
tool network restriction or general environment filtering. The server resolves
the configured `--auth-token-env` variable name and removes that single variable
from native child environments (C3); provider credentials and other inherited
variables remain, and a deliberate same-user inspection of the parent server
process can still read the bearer. Commands run as the launching OS user and can
access that user's files and environment secrets. Treat the entire guest,
including mounted shares, as accessible to commands.

This mode changes local tool execution only. Server authentication, scoped
peer grants, delegation limits, budgets, cancellation, process reaping,
execution records and durable session consistency still apply. A scoped
protocol cannot isolate secrets from a native command running as the same user.
For [scoped work](../contracts/08-peer-negotiation.md#authority-across-participants),
deny dispatch if the selected execution domain cannot enforce the caller's
limits. In particular, sharing a guest with the operator does not protect
control credentials in an inherited environment. Selecting Unrestricted
does not delegate the operator's authority to a peer or child.

## Approval and profile rules

For [Task 26](../tasks/26-final-core-boundary-and-freeze.md#standalone-defaults-and-extension-responsibilities),
apply the operator's execution policy, the caller's grants, the parent
delegation limits and the selected profile together. Each can narrow access;
none can widen another. Enforce the result at dispatch, not just in the
model's tool list. A Skill supplies instructions, never authority.

Normal adds no role restriction. ReadOnly denies non-read operations and
calls requiring approval without prompting, even under Unrestricted.
Preserve the [stdio `read_only` guarantee](../contracts/06-stdio-protocol.md):
a profile name, prompt or tool's self-description cannot establish it.
Resolve profile instructions, permitted model and constraints at admission.
Switching roles affects future submissions only. A child cannot recover
permissions its parent lacks. Pin tool registrations at admission and keep
session approvals subject-specific. A decision provider's authorization
cannot substitute for a revoked initiator or parent grant.

Evaluate hard denials first. Automatically permitted calls proceed directly.
Only calls still requiring approval enter one of these paths:

| Policy | Handling of pending calls |
| --- | --- |
| Manual (built in) | Ask the operator through the trusted channel. Deny if no handler is available. |
| Deny (built in) | Reject without prompting. |
| External decision provider (used by Auto) | Ask the operator-designated provider only for explicitly delegated calls. Deny all other pending calls without prompting. |

Strict with Auto reviews each eligible mutation and command. Development
with Auto reviews only calls that would otherwise prompt. Unrestricted
local execution produces no tool approval requests. Auto cannot satisfy
a human-only gate or turn a hard denial into an approval.

Grant decision authority separately from ordinary extension hooks and
human approvals. Send only authorized, bounded context. Bind each reply to
the designated principal, session instance, run, call, tool implementation,
normalized arguments, scope and deadline. Recheck authority and cancellation
before consuming an allow once. Reject stale, malformed or missing replies,
timeouts, disconnections and revocation without fallback to a human or
automatic execution. Record the source, outcome and redacted reason.

## Loopback HTTP server trust boundary

`nxa-server` binds only to `127.0.0.1`; loopback binding is not caller authentication. Enabling real tools or configuring a live provider requires `--auth-token-env NAME` and a token read from that environment variable before the listener binds. The token is exactly 64 hexadecimal characters (32 bytes represented as hex); generate it from an OS cryptographic random source, keep it out of command arguments, URLs, configuration files, logs, and responses, and restart the server to rotate it. The credential is server-wide: its holder can submit, inspect, approve/deny, cancel, and edit server configuration. Session and run IDs are correlation identities, not credentials. HTTP remains unencrypted and this mechanism does not isolate mutually untrusted processes running as the same user.

The health endpoint and embedded static web shell (`GET /`, `GET /assets/app.css`, `GET /assets/app.js`) are unauthenticated. The shell contains no credentials or runtime data. Other routes require `Authorization: Bearer …` whenever a credential is configured or real tools/providers are enabled. The no-token API exception is limited to a no-tools server with no configured provider or bearer token; it cannot start a model run, and configuration and project writes still require a configured bearer credential. Requests, including static assets, must carry `Host: 127.0.0.1:<bound-port>` or `localhost:<bound-port>`; optional Origin must be same-origin HTTP. Missing/invalid Host, `Origin: null`, cross-origin Origin, and duplicate Host/Origin/Authorization/Content-Length headers are rejected. No CORS preflight or credential-in-URL form is supported. Browser clients must send the bearer header explicitly, including when consuming SSE; native `EventSource` cannot do this directly, so the web client reads the stream with `fetch` and an `AbortController`.

The shell uses a same-origin content security policy without inline scripts/styles and denies framing. It renders model, tool, approval, and error text through text nodes rather than HTML. Its Markdown renderer builds element nodes itself and treats raw HTML as text; links are limited to `http`, `https`, and `mailto`, with `noopener noreferrer` on external targets. The Web client can remember the server bearer in same-origin browser storage. Do not load third-party code in that origin or pass this operator credential to an extension; see the [extension trust model](17-extensibility.md#5-threat-model-and-verification-obligations). A run already executing on the server is not cancelled by page navigation, disconnection, or stream loss. The client surfaces unknown outcomes rather than retrying submissions, approvals, or cancellations blindly.

The web API can add provider/model configuration and project roots, so the bearer token is also an operator-configuration credential for these routes: a holder can expand future model destinations and local tool roots. These writes are refused when no server bearer credential is configured, including on a no-tools server. API keys may be supplied for provider creation, key replacement, or a preset catalog lookup. They are not returned by the API, written to the provider document, or forwarded to redirects. Catalog lookup uses a preset or saved direct endpoint and does not persist draft keys or run inference. Project addition is available only when local real tools are running; paths are canonicalized and existing absolute directories are required. The filesystem root, the user's home or any ancestor, common system roots, and known credential directories are refused. The startup `--tools-root` is selected by the operator and is not revalidated under the stricter web-addition rule. Project metadata is saved next to the user configuration in an owner-only `projects.json`; project removal refuses the reserved startup root and any root still referenced by a retained session. Each run resolves its provider adapter at admission. An endpoint edit can therefore send an existing conversation to the new destination on its next run. Accepted runs and session tool registrations are unchanged.

Headless mode without an explicitly configured approval handler denies confirmation-required calls rather than waiting indefinitely or switching to automatic approval. Project/temp calls remain automatic in development mode. Restored history never reinstates old grants.

Automatic session persistence is a separately configured host operation in local application storage outside the project. It is not blanket permission for a model or plugin to write files. An existing relay profile authorizes only the selected provider destination and its assigned credentials, not new tool network access or silent forwarding elsewhere.

Keep security checks at their actual enforcement boundary. Avoid repeating immutable validation, but recheck grant validity, cancellation, deadlines, and revoked policy where they can change before dispatch. Simplicity does not justify a fail-open path.

## Filesystem and Process Safety

Do not validate filesystem scope using string prefixes alone. Account for traversal, symlinks, nonexistent write targets, and check/use races in the relevant platform adapter. Where a guarantee cannot be enforced, report the limitation and require appropriate authorization.

Launching plugins should use explicit executables and argument arrays with a controlled environment. Do not leak provider credentials into every child process. Shell tools require their own explicit authorization and remain capable of broad effects within the granted trust model.

Cancellation and process-group termination are not guaranteed containment of detached or hostile descendants. Preserve uncertain outcomes instead of declaring rollback or exactly-once execution.

## Privacy and Output Handling

Send only authorized context to the configured provider. Enabling a provider does not authorize reading or uploading every file. Credentials are external secret references, not persisted conversation fields.

The same privacy boundary applies to relay services. Do not silently substitute a relay for another provider or pass unrelated vendor keys to it. Local relay processes, when eventually supported, receive only explicit environment/credential grants.

Redact sensitive data from errors, operational logs, fixtures, and performance artifacts. Apply retention rules to conversation history, tool output, and opaque provider state; these may contain private information even when not human-readable.

Treat terminal control sequences in external output as untrusted. Render or escape content without allowing arbitrary terminal commands, clipboard operations, or control-sequence injection. Restore terminal state on shutdown and failure paths.

Do not automatically dereference tool-returned URLs or resource references. Fetching a resource is a separate authorized operation with its own size and network limits.

## Separate Isolation Work

Before claiming support for untrusted plugins, define and implement an isolation boundary for both Linux and macOS. The separate design must address filesystem, network, process creation, environment/credentials, CPU, memory, descriptors, timeout, and cleanup.

Specify how policies are enforced by the OS, how unsupported restrictions fail closed, and which escapes or platform limitations remain. Do not select a particular sandbox technology merely to fill this document.

Isolation must fit behind executor boundaries rather than adding sandbox APIs to domain messages. Until implemented and tested, the supported trust model remains explicitly trusted code.

### `host_exec` v1 boundary

Strict and Development register sandboxed `host_exec`; its mandatory backend must pass a probe (`sandbox-exec` on macOS, `bwrap` on Linux), otherwise calls are denied without spawning a command. It never falls back to an unsandboxed child, and other filesystem tools remain available. Calls accept a non-empty argv array and do not automatically invoke a shell. Development mode additionally accepts one existing `write_dir`; external access must receive runtime approval before the adapter accepts its canonical scope. A failed command is never automatically replayed with wider permissions. Strict approvals remain bound to exact normalized arguments. The working directory is the configured project root.

Explicit Unrestricted uses a separate `host_exec` adapter accepting `argv` and
optional `cwd`. It checks the canonical directory against the dispatch scope,
then shares the process-group, deadline, output and cleanup machinery with
the sandboxed executor. Scoped HTTP sessions are refused in this domain.
Read-only Helpers receive only the project reader set. Desktop execution
links cannot turn on native execution, including links in rendered model output.

Strict mode retains selected system/toolchain reads and project-only writes. Development mode grants broad reads and project/temp writes, inherits only PATH from the host, clears other environment variables, sets HOME to a nonexistent location, and supplies TMPDIR and PYTHONDONTWRITEBYTECODE. This supports interpreters located outside standard system paths without inheriting provider credentials. Both modes enable networking by default without changing their approval rules. macOS allows outgoing connections plus selected system DNS/TLS reads; Linux online mode shares the host network namespace, exposing host/LAN/metadata services and permitting listeners according to OS policy. Offline mode retains IP network denial/private namespace behavior; it is not a universal Unix-socket or data-exfiltration boundary. Readable project data can be uploaded in online mode. No proxy variables, SSH agent, or provider credentials are automatically inherited; networking is not authenticated registry/Git support. Sandbox initialization failures still deny execution without fallback.

Built-in protected paths are the launching user's `.ssh`, `.aws`, `.gnupg`, `.azure`, `.config/gcloud`, `.config/gh`, `.kube`, `.netrc`, `.npmrc`, and `.pypirc`, plus `.env`, `.env.local`, `.env.production`, `.env.development`, and `.env.test` directly under home/project. Development startup requires an existing absolute host HOME so this guard is not silently omitted. Home aliases and existing symlink targets are also protected; canonical permission paths must be UTF-8. File tools reject these paths and filter protected entries from listings/search traversal. macOS denies read/write access explicitly; Linux masks existing protected directories/files **after** all writable binds. This is a known-path guard, not exhaustive secret discovery: nested/custom credential files, hard-link aliases, other users' credentials, and files created concurrently outside those known paths are not guaranteed protected. Broad exec output can disclose any readable data to the model. Choose strict mode when that read exposure is unacceptable.

Canonical path checks and dispatch revalidation prevent ordinary traversal/symlink scope changes but are not race-free filesystem capabilities. Host-concurrent rename/mount/symlink changes remain a check/use limitation. Session grants do not remove it.

The current executor bounds captured stdout/stderr, checks cancellation and deadlines while polling, and terminates/waits for the sandbox process group. Linux additionally uses a PID namespace and `--die-with-parent`; effects after cancellation or timeout remain `Unknown`, since termination does not establish rollback. Deliberately detached descendants and sandbox escapes are not claimed to be contained. Backend installation/availability is not proof against every OS sandbox escape. Linux `bwrap` behavior must be adversarially validated on a supported Linux host before claiming Linux isolation; unsupported or missing backends fail closed.

On macOS the system `/usr/bin/sandbox-exec` is located independently of PATH. The profile permits reading the root directory itself with `(literal "/")`, needed for process startup; it does not grant recursive root access with `(subpath "/")`. Startup probing uses the same cleared environment and working directory as execution. Denials distinguish a missing backend program, a program that could not be launched, and an unsuccessful initialization probe, without exposing raw probe output or falling back to ordinary execution.

## Required Safety Tests

Test denied and stale approvals, changed tool definitions, malformed calls, output limits, control-sequence handling, scoped file operations, cancellation after effects, and recovery of uncertain operations. Add platform-specific adversarial tests before making isolation claims.

## Related Documents

- [Tool contract](../contracts/02-tool.md)
- [Commands and events](../contracts/03-command-events.md)
- [Session store](../contracts/04-session-store.md)
- [Configuration](../contracts/05-configuration.md)
- [First-release defaults](decisions/01-first-release-defaults.md)
- [API relay](08-api-relay.md)
- [Optional container execution](11-container-execution.md) (internal prototype only; unvalidated and not part of current local policy)
