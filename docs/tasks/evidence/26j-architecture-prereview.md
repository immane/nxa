# Task 26J read-only architecture pre-review

**Status:** preliminary static assessment, not acceptance of 26J, 26K or the final
release candidate. No files, binaries or running candidate processes were used
to compile or exercise new behavior during this review.

**Baseline:** `6fd30080099e511af4246849decbe91cb6be7637` on
`fix/website-manual-provider-setup`, clean worktree at the time of review
(2027-01-01). The reviewed [Task 26](../26-final-core-boundary-and-freeze.md)
scope remains 26J–26M; 26E–26I stay accepted and 26J–26M stay unchecked.

## 1. Signed baseline checked

The two existing default variants under
`dist/26final2.1798733361/` passed strict deep signature verification and matched
the recorded payload and DMG digests:

| Variant | Payload SHA-256 | Signed DMG | DMG SHA-256 | Strict gate headroom |
| --- | --- | ---: | --- | ---: |
| Full | `8d08e054b144d13ed0b85a68e359766d7372a4f0d63cd4d5f172285f82eb5519` | 1,474,314 B | `58c2ebe859f051da9716ae41a1f910f974300fe57c2c72f225b6afe843c55e00` | 246 B |
| Core/Server-minimal | `c6d29d51cb39b5953c9ad315285543dc36611253f9ec5b37d248a621f6bb2a88` | 1,076,558 B | `b308d2ab8338b3c9681d188e4e3e62940ef28624917309b8d9a1b1795927b9e2` | 398,002 B |

This verifies the existing baseline artifacts only. It does not pin a new 26J
acceptance candidate or rerun the external acceptance matrix.

## 2. Static boundary findings

The 26E–26I core mechanisms exist, but the signed executables do not currently
expose a complete public route from an out-of-process peer to runtime
operations. The existing [26A consumer audit](26a-consumers.md#4-26k-consumer-map)
already identifies the corresponding missing product operations; this review
rechecks the 26J connection boundary against the accepted host interfaces.

1. **The shipped peer stdio path is a transport check only.**
   `crates/nxa-headless/src/peer.rs` negotiates only `transport.check.v1`,
   rejects other required capabilities and reports
   `{"backend":"none","permission_mode":null}`. That is the intended 26D
   boundary and must not acquire runtime authority implicitly.
2. **The scoped extension adapter is not installed by shipped binaries.**
   `Server::set_extension_control` in `crates/nxa-server/src/server.rs` is
   disabled by default; the binary has no flag that installs it. Existing
   installers are test code. The scoped routes therefore are not a usable
   external runtime entry point in either signed variant.
3. **Advanced extension mechanisms are process-local host APIs.**
   Runtime composition, profiles, host tools and host providers are installed
   through `Server::set_runtime_composer`, `set_extension_profiles`,
   `set_host_tools` and `set_host_provider`. `ConnectionGrant` and
   `ExtensionControl::issue_connection` are also host-process interfaces. An
   independent peer using no private crates cannot call them as currently
   packaged.
4. **Public capability coverage is incomplete.**
   `docs/contracts/08-peer-negotiation.md` defines only
   `transport.check.v1`, `profile.constraints.v1` and `approval.decision.v1`.
   The shipped peer negotiates only the first. Public mappings for observation,
   context contribution, hooks, dynamic tools and external providers are not
   yet defined. The largest real per-binding offer required by 26K cannot be
   demonstrated from these three definitions alone.
5. **No bundled-host discovery and launch path was found.**
   Inspection of `packaging/macos/NXA/main.swift` and
   `scripts/package-macos-dmg.sh` found no discovery/on-demand launch of a
   reference peer from an explicit trusted bundle location. The current launcher
   paths locate the bundled `nxa` executable, not an external host. This agrees
   with the 26A audit and leaves the optional bundled-host row unimplemented.

These are boundaries to design through, not a finding that the 26E–26I runtime
implementation is unusable. A minimal trusted public connection layer can
reuse the existing authority, cancellation and receipt mechanisms.

## 3. 26K feasibility from this baseline

Statuses are static readiness judgments; every row still requires recorded
26K execution against one pinned binary.

| 26K external proof | Static readiness | Gap at this baseline |
| --- | --- | --- |
| Memory and RAG | Blocked | No public peer path for scoped read, contribution, expiry and budget handling |
| Goal and Supervisor | Partial | Operator controls exist; scoped external observation/control connection is not shipped |
| Auto Review | Blocked | No public pre-completion review callback |
| External approval decision | Blocked | Core delegated-decision machinery is host-only; no shipped peer binding |
| External agent profile | Blocked | Profile resolver and constraints are host APIs; no external contribution route |
| Built-in profile parity | Partial | Built-ins can be exercised; external comparison path is missing |
| Rewind and Checkpoint | Partial | History/restore mechanisms exist; external boundary and stale-write proof remain |
| Multi-agent and background transfer | Blocked | Child/task transfer and scoped control are not exposed externally |
| Dynamic tool and existing Plugin v2 | Partial | Plugin v2 is shipped; dynamic external tool negotiation and unload are missing |
| Custom provider and remote execution | Blocked | Host provider/tool ports are in-process APIs; no public external provider protocol |
| Independent client | Existing path | stdio v1 and HTTP operator workflows can be exercised against the signed binaries |
| Feature variants | Existing path | Both variants and disabled-surface behavior exist; complete 26K evidence still required |
| Optional bundled host | Blocked | No trusted bundle discovery and on-demand launch path |

Summary: **2 rows can start from existing paths, 4 are partial and 7 have a
clear public-interface blocker.** None of the rows is accepted by this review.

## 4. Suggested direction (proposal, not accepted design)

Keep a small trusted connection layer inside Core and run the reference host
out of process. Core retains identity binding, capability negotiation,
authority and scope checks, final execution, timeout/cancellation and resource
ownership. The reference host supplies representative extension behavior and
test orchestration with no private crate access, package manager or production
registry.

Preserve these invariants during that work:

- `transport.check.v1` never grants runtime authority.
- stdio v1 keeps its current meanings and operator workflow.
- Runtime peer connections are explicit and binding-specific, not a default
  route; do not expose the operator bearer or `ConnectionGrant` ownership to a
  peer.
- Every operation rechecks live grant, target, policy and budget at dispatch
  and delivery; revocation and disconnect stop pending work without fallback to
  weaker execution.
- Do not implement Task 27 production host features such as package management,
  marketplaces or installation discovery.
- Reuse existing runtime mechanisms rather than adding a second execution path.

A likely execution order, proposed for follow-up authorization:

1. **26J.0** — Define the public capability list and protocol mappings, including
   limits and untrusted payload rules.
2. **26J.1** — Add the minimal trusted runtime connection and explicit operator
   binding, with no default activation.
3. **26J.2** — Exercise one real authorized operation and one callback against
   the signed candidate; rebuild and measure both default variants immediately.
4. **26J.3** — Fill only the public adapters required by the 26K matrix.
5. **26J.4** — Implement the independent reference host and deterministic
   fixtures.
6. **26J.5** — Pin the candidate digest, run the matrix against that binary and
   complete joint security review.

**Decision point:** 26J.2 is the first size checkpoint. Full has only 246 B of
strict-gate headroom, and exposing previously unreferenced internal code may
pull additional code into the linked executable. No build-size estimate has
been measured yet. Do not expand all external adapters before measuring the
minimal connection; do not trade away Container support, permission checks or
standalone behavior to fit.

## 5. Rough planning estimates

Assuming AI-agent development including tests, fixes and review, and excluding
environment waits and major rework:

| Work | Rough effort | Suggested primary model | Review / decision support |
| --- | ---: | --- | --- |
| 26J | 8–18 h | `openai/gpt-6.3-astra#medium` for 26J.0–J.2; `opencode-go/deepseek-v4.1-flash#max` for repetitive adapters and fixtures | Astra Medium for boundary and security review |
| 26K | 8–16 h | `opencode-go/deepseek-v4.1-flash#max` | Astra Medium for approval, lifecycle, provider and transfer rows |
| 26L | 6–14 h | `opencode-go/deepseek-v4.1-flash#max` | Astra Medium for complex size optimization and security regression review |
| 26M | 2–4 h | `opencode-go/deepseek-v4.1-flash#max` | Astra Medium read-only final freeze review |

Total rough effort is **24–52 h**, revised upward from an earlier 13–28 h
estimate because a public connection layer must be completed before the full
26K matrix can run. These estimates and model assignments are planning notes,
not contracts or acceptance evidence; no automatic model escalation is implied.

## 6. What remains unverified

- No new connection layer was implemented or compiled.
- No staged, timed, revoked, malformed or crashing external peer behavior was
  exercised in this review.
- The signed binary growth caused by exposing the required public boundary is
  unknown; both variants must be rebuilt and remeasured after any change.
- 26J–26M remain unstarted and unchecked; this review does not advance the
  `0.7.0` freeze or release gate.
