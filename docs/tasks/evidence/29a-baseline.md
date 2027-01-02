# 29A baseline evidence

**Source:** `6585d29193254391a862ccc10db1ed6825f1967f` (`0.7.0-beta.0`).
Captured before any extraction. Current status after the 2027-01-02
default-package decision: Container is omitted from default packages while its
source and tests remain integrated for Task 29 restoration; the other 11
candidates remain integrated/retained.
Tag `v0.6.1-beta` vs `6585d291`: **no engine source diff**—only
version/lockfile, docs/i18n, website patch/tests and WebVM version assertions
differ. Baseline/build provenance/checks:
[Task 26B — Integrated feasibility](../../measurements.md#task-26b--integrated-feasibility).
Run selectors from the pinned checkout, adding `--locked --offline` before
Cargo's `--` separator. These are replay instructions; the linked checks
identify the subset actually run. Docker cases require cached fixtures.

**Shared:** Unix rev-2 config `NXA_CONFIG` > `$XDG_CONFIG_HOME/nxa/config.json` >
`$HOME/.config/nxa/config.json`; Server `--config` wins; stored keys in adjacent
`credentials.json` (`0600`); rev-1 JSONC operational settings (`defaults`,
`profiles.tui`/`server`) are distinct from TUI settings. See the
[configuration contract](../../contracts/05-configuration.md) for Windows.
Server loopback-only; real tools/configured
providers need 64-hex bearer (`--auth-token-env`), never extension/session
grant. Default release packages enable `session-tasks-internal` and omit
`container`; default Cargo lacks both. Container remains an explicit feature
build. Unsupported platform/feature fails explicitly.

## 1. Container — omitted from default packages, source retained

- Current packaging: default `0.7.0` macOS/Linux packages and
  `scripts/install.sh` omit `container`. Explicit feature builds and the
  companion remain available; supported distribution restoration is Task 29.
- Entry: Unix TUI/Web/Server/Headless; `--execution container`; Server needs `--tools real` + auth; strict/Windows refuse; Docker `default` context + cached digest images only; experimental.
- Config/grant: `container_images`; `NXA_CONTAINER_ALLOCATION`, `NXA_CONTAINER_MOUNTS`, `NXA_CONTAINER_PROJECTS`, `NXA_CONTAINER_LIMITS`; companion `NXA_CONTAINER_BACKEND`; project files + `host_exec`; Helpers/tasks unavailable.
- Observe/fail: Plan read-only; managed sessions use separate Build/Plan pairs, disposable sessions recreate on switch. Uncertain dispatch can quarantine the transport; no blind retry or local fallback. Missing feature/image/backend/auth/workspace or cleanup failure blocks use.
- Sources: [allocation](../../../crates/nxa-container/src/allocation.rs), [worker protocol](../../../crates/nxa-container/src/worker_protocol.rs), [companion client](../../../crates/nxa-container/src/companion/client.rs), [core_workflow.py](../../../crates/nxa-tui/tests/core_workflow.py).
- Selectors:
  - `cargo test -p nxa-container`
  - `cargo test -p nxa-container --features companion-client --test behavior -- companion`
  - `cargo test -p nxa-headless --features container --test stdio -- container_`
  - `cargo test -p nxa-server --features container --test behavior -- container_`
  - `NXA_TEST_GATEWAY_IMAGE=<id> NXA_TEST_WORKLOAD_IMAGE=<id> python3 -B crates/nxa-tui/tests/core_workflow.py <host> --multicall --container`
- SDK gap: Task 28: trusted host backend (not extension grant) for launch, mounts/network/budget, cancel, receipts, cleanup, unavailable; no bearer/fallback.

## 2. Helpers (Explore, Propose, Edit) — retained, integrated

- Entry: Unix Server/Web + TUI/stdio Headless; Windows unavailable; `nxa run` tool-free. Server Explore/Propose need non-Free model + project; Edit local Development Build only; TUI/stdio explicit `delegate_await`.
- Config/grant: Parent/allowlisted model, thinking inherit/off/low, project-jailed reads, ≤4 KiB task/≤8 KiB result, parent budgets, no recursion. Edit 1–8 existing files via `host_patch` ownership; no commands/plugins.
- Observe/fail: `delegate_start` job id; `delegate_await` result or validated `{path,old_text,new_text}`; stale/foreign/replayed/ambiguous refuse; Edit receipt; parent stop revokes, cancel not rollback; follow-up tool-free/60 s.
- Sources: [bootstrap](../../../crates/nxa-bootstrap/src/delegation.rs), [role prompts](../../../crates/nxa-runtime/src/runtime.rs#L2229), [server tests](../../../crates/nxa-server/tests/writable_helpers.rs).
- Selectors:
  - `cargo test -p nxa-runtime --lib -- delegation`
  - `cargo test -p nxa-headless --test parity -- explore`
  - `cargo test -p nxa-server --test behavior -- helper`
  - `node --test crates/nxa-server/tests/web_tools.mjs crates/nxa-server/tests/web_inbox.mjs`
- SDK gap: Host-authorized child create/collect, role/Skill + model limits, narrowed tools/delegation, budgets, typed outcomes, separate edit authority; host checks target/ownership/deadlines; no raw handles/approval/inheritance.

## 3. `/btw` side question — retained, integrated

- Entry: Web/desktop Server only, bound configured model (Free: Web consent/auth); not TUI/CLI/Headless. `POST /sessions/{sid}/side-question` `{question}`; Web `/btw` separate dialog.
- Config/grant: Session model temporary; no tools/Skill/attachments/steer/queue/approval. 1–4096 B question; ≤24 KiB/32-message context; 768 output tokens, 30 s, one/runtime; no history/continuation/mutation.
- Observe/fail: Ephemeral answer/usage; main run/transcript/queue unchanged. Bad/no-model/pending/concurrent/provider 400/409/503; Web keeps draft, reuses pending, no blind retry; pending blocks reclamation.
- Sources: [runtime](../../../crates/nxa-runtime/src/runtime.rs), [web_inbox.mjs](../../../crates/nxa-server/tests/web_inbox.mjs).
- Selectors:
  - `cargo test -p nxa-runtime --lib -- side_question`
  - `node --test crates/nxa-server/tests/web_inbox.mjs crates/nxa-server/tests/web_i18n.mjs`
- SDK gap: Bounded scoped context read (revision/provenance/truncation), one ephemeral request with cancel/usage caps, separate view; host enforces credentials/no tools/history.

## 4. Plugin management — retained, integrated

- Entry: Unix auth Web/Server, local real tools (Development or Strict/RealFiles); not TUI/Headless/no-tools/Container/Windows. `GET/POST /plugins` + Settings → Plugins; Node samples installed separately.
- Config/grant: `plugins.json` beside config; 64 manifests, 1–8 tools, ≤55 enabled; v1 argv, v2 stdin, v2 session worker; import off; enable fresh grant; disable revokes grants/approvals; remove disabled only; macOS read-only dir grant.
  Exact-call approval, sandbox, 8 workers, 32/64 KiB, 120 s idle, no replay.
- Observe/fail: Inventory: manifest/grant/enabled; bad/duplicate/oversized/unknown-field/capacity manifests don't mutate catalog; missing read dir fails closed; revoked/crashed worker no dispatch; disable doesn't kill running process; grants unsynced across Servers.
- Sources: [catalog](../../../crates/nxa-server/src/server/plugins.rs), [nxa-tools/plugins.rs](../../../crates/nxa-tools/src/plugins.rs), [plugin_lifecycle.py](../../../crates/nxa-tui/tests/plugin_lifecycle.py).
- Selectors:
  - `cargo test -p nxa-tools --lib -- plugins::tests`
  - `cargo test -p nxa-tools --lib -- exec::session::tests`
  - `cargo test -p nxa-server --lib -- server::plugins::tests`
  - `python3 -B crates/nxa-tui/tests/plugin_lifecycle.py <binary> --multicall`
- SDK gap: Host-mediated registration, schema validation, enable/disable/remove, grants/revocation, bounded calls/events, operator UI; extensions never write `plugins.json`, inject UI, get bearer or bypass policy.

## 5. Provider presets — retained, integrated

- Entry: Shared presets for TUI `:connect` (Windows managed store), auth Web Settings Providers, Unix `nxa config` wizard (not Windows): DeepSeek, OpenCode Go, OpenAI, Anthropic, OpenRouter, Ollama, custom.
- Config/grant: Host-validated endpoints; keys in `credentials.json` (`0600`)/env ref, never config/output; Ollama nonsecret. Catalog read-only until save; Server mutations bearer-auth; unique IDs; wizard `--check-config`/locks/atomic bounded rev-2 replace.
- Observe/fail: Adds provider/selectable model; bad key, unknown preset, duplicate/conflicting IDs, save/validation failure explicit (static diagnostics, draft kept); discovery falls back manual; no redirects/credential output.
- Sources: [presets.rs](../../../crates/nxa-config/src/presets.rs), [server_config.rs](../../../crates/nxa-server/tests/server_config.rs).
- Selectors:
  - `cargo test -p nxa-config --lib -- presets`
  - `cargo test -p nxa-server --test behavior -- preset_saves_the_provider_and_its_default_without_overwriting_existing_ids`
  - `cargo test -p nxa-tui --lib -- preset_discovery_saves_only_a_reference_and_preserves_the_first_key`
  - `node --test crates/nxa-server/tests/web_settings.mjs crates/nxa-server/tests/web_provider_setup.mjs`
- SDK gap: May package updated recommendations; manual entry, origin/destination checks, credential binding stay host. Need declarative presets + authorized settings/views without secrets/bearer; scoped adapter has no config routes.

## 6. Free (Auto) — retained, integrated

- Entry: TUI `:connect`/catalog + local Headless; auth Web/Server consent prompt; Windows WebView shows it, live request unrecorded; WebVM Playground Kilo zero-key route; never saved as provider.
- Config/grant: Runtime-only `@free`; reviewed routes `free/Kilo/kilo-auto/free` (streamed) and `free/Vireonix/auto` (non-streamed). No key/token/credential lookup or config/recent writes; Web/Server needs local bearer (`403`); host validates route/model.
- Observe/fail: Consent before discovery/send; filters reviewed models; none -> unavailable; TUI rate limit rotates selection, no recorded use; failed task no replay. Errors explicit, no configured/keyed fallback; chat/code/tool data goes to Kilo/Vireonix.
- Sources: [provider.rs](../../../crates/nxa-openai/src/provider.rs), [web_provider_setup.mjs](../../../crates/nxa-server/tests/web_provider_setup.mjs).
- Selectors:
  - `cargo test -p nxa-openai --lib -- free_`
  - `cargo test -p nxa-headless --lib -- free_selection_needs_no_configured_model_or_credential`
  - `cargo test -p nxa-tui --lib -- free_`
  - `cargo test -p nxa-server --lib -- free_sessions_require_local_auth_and_a_known_anonymous_binding` (Unix)
  - `node --test crates/nxa-server/tests/web_inbox.mjs crates/nxa-server/tests/web_provider_setup.mjs`
- SDK gap: Core keeps minimal Free; external catalogs/selection need host-enforced anonymous origins, consent, key isolation; need discovery/selection, consent events, safe binding. Scoped adapter rejects unconfigured `@free`; no catalog/consent op.

## 7. Skills — retained, integrated

- Entry: Unix only: in-process TUI, stdio Headless, auth Web/Server; not Windows. Only local user Skills (project API disabled). Web `/skills` browse/preview/Use; TUI `:skills [user:name]`, use/clear; stdio `skills.list`/`preview`/`submit.skill`.
- Config/grant: `skills/<name>/SKILL.md` beside config; name matches folder, nonempty description; 4 KiB header/16 KiB body; rejects links/escapes/controls. Instructions never authority; one run only (not steer/btw/no model); preview/list no run; Server/Web auth.
- Observe/fail: Selected body attributed in that run's instructions (JSON ref + policy caveat), never later runs/history; bad/missing/oversized/unknown ID/source rejects; Windows unavailable; malformed entries don't break siblings; no auto/install/update.
- Sources: [skills.rs](../../../crates/nxa-tools/src/skills.rs), [provider_sessions.rs](../../../crates/nxa-server/tests/provider_sessions.rs).
- Selectors:
  - `cargo test -p nxa-tools --lib -- skills::tests`
  - `cargo test -p nxa-headless --test stdio -- skill`
  - `cargo test -p nxa-server --test behavior -- selected_skill_reaches_only_its_run_and_missing_skill_is_refused`
  - `cargo test -p nxa-server --lib -- web_skills_only_preview_enabled_local_user_ids` (Unix)
  - `cargo test -p nxa-tui --lib -- skill`
- SDK gap: Need scoped catalog/preview/manage, private Skill state, bounded attributed instruction contribution (revision/expiry/budget); host keeps basic local Skills; content never authority. stdio v1 one host-selected Skill; HTTP/Rust SDK no Skill/contribution.

## 8. Context (compaction, summaries, archive) — retained, integrated

- Entry: Shared Runtime/Bootstrap across all clients/platforms using provider model/context settings and optional session store; toolsets independent.
- Config/grant: Rev-2 `context_management` `{trigger_percent:80,target_percent:10,strategy:summarize|truncate}`, summary model/cap/background; `context_window_tokens`/`max_output_tokens`; budgets.
  Unknown window 1 MiB guard; summary route/cap frozen; host-owned reduction/archive; `host_archive` needs store + read policy; derived memory untrusted (8 KiB).
- Observe/fail: Previews/pruning, then Summarize (isolated tool-free bounded requests/chunks, atomic commit) or Truncate; failure/cancel/timeout preserve conversation; pairing/uncertain outcomes pinned; archive reads via opaque ref across reopen; wrong session/scope/path refused.
- Sources: [nxa-context](../../../crates/nxa-context/src/lib.rs), [context_compaction.rs](../../../crates/nxa-runtime/src/runtime/context_compaction.rs).
- Selectors:
  - `cargo test -p nxa-config --test context_management`
  - `cargo test -p nxa-context --lib`
  - `cargo test -p nxa-runtime --lib -- context_`
  - `cargo test -p nxa-runtime --lib -- archive`
  - `cargo test -p nxa-integration --test context_compaction`
- SDK gap: Bounded scoped history/summary read, attributed proposals (source/revision/trust/priority/expiry/dedupe/budget), lifecycle events/cancel; host owns compaction/archive/evidence/final request; no archive replacement/silent discard; scoped HTTP only projects `context.reduced`.

## 9. Background work (session tasks) — retained, integrated

- Entry: macOS/Linux only, `session-tasks-internal` (release builds enable it; default Cargo lacks); auth Server/Web + stdio TUI/Headless.
  Restored/in-process/Windows/Container/strict/no-tools/scripted ineligible; no Ctrl+B. `host_exec` background:true; `task` list|output|wait|stop; Server `/sessions/{sid}/tasks`; stdio `task-views-v1`/`session.create-tasks`/`task.inspect`.
- Config/grant: Server `task_completions:true` negotiates steer|queue (Chat Completions only); stdio explicit collection. Auth local Development live session; inherits foreground consent with independent approvals; same-session `task` auto; no cross-session/restored. Limits 2/8 active, 300 s expiry, 16 KiB/4 MiB output, wait ≤30 s, 60 s notifications.
- Observe/fail: Start confirms spawn only; terminal exit/signal/timeout/cancel/cleanup; untrusted UTF-8-safe pages/offsets; `task.wait` claim only; views/stop don't consume; cancel/close/EOF/revocation/shutdown reap groups, no orphan/replay; slow output doesn't block pipes; unsupported host denies.
- Sources: [command.rs](../../../crates/nxa-schedule/src/command.rs), [exec/tasks.rs](../../../crates/nxa-tools/src/exec/tasks.rs).
- Selectors:
  - `cargo test -p nxa-runtime --features session-tasks-internal --lib -- background_commands_inherit_foreground_consent`
  - `cargo test -p nxa-tools --features session-tasks-internal --lib -- exec::tasks`
  - `cargo test -p nxa-server --features session-tasks-internal --test behavior -- task_`
  - `cargo test -p nxa-headless --features session-tasks-internal --test stdio -- task_`
  - `cargo test -p nxa-tui --features session-tasks-internal --lib -- task_`
  - `node --test crates/nxa-server/tests/web_tasks.mjs`
  - `python3 -B crates/nxa-tui/tests/linux_release_tasks.py <installed-nxa>` (Linux)
- SDK gap: Scoped task lifecycle/receipts, explicit inspect/cancel, completion/follow-up hooks, reconciliation without granting permission; host keeps supervision/cancel/cleanup. Scoped HTTP/Rust SDK no task API; stdio views TUI/Headless-only.

## 10. Wizard (Unix configuration helper) — retained, integrated

- Entry: macOS/Linux only: `nxa config [provider|model]` resolves sibling `nxa-config-multicall` by path (no `PATH` fallback); `config.sh` bundled helper + validator. Web/TUI setup separate; Windows no Unix wizard (read-only `NXA_CONFIG`).
- Config/grant: Python 3; `NXA_CONFIG`/XDG/HOME; add/edit/delete providers/models (presets/custom); hidden key to `credentials.json` (`0600`, dir `0700`) or env ref, Ollama nonsecret; bound rev-2 output, bundled `--check-config`, locks, atomic replace, no dir create; refuses symlinks/concurrent change; preserves fields.
- Observe/fail: Static `nxa-config:` exit 1 (usage 2); missing python/validator, bad/duplicate/unknown fields, endpoint/credential/limits, busy lock/tty, changed file or overflow fail without overwrite; credential second-save partial; discovery falls back manual; writes only config/credentials.
- Sources: [config.sh](../../../scripts/config.sh), [test-config.py](../../../scripts/test-config.py).
- Selectors:
  - `cargo test -p nxa-cli --test behavior -- config_uses_its_bundle_wizard_and_validator_through_a_shell_link`
  - `python3 scripts/test-config.py` (needs `nxa-server` on `PATH`)
  - `python3 -B scripts/test-release.py`
- SDK gap: If extracted, separate config client reusing host settings/credential input; never bearer/plaintext keys in extension; host validates destinations/credentials. SDK lacks these; core keeps manual entry.

## 11. Rendering (math, syntax highlighting, previews) — retained, integrated

- Entry: Embedded Web/desktop renderer (`web/app.js`, `app.css`, `index.html`) and TUI `markdown.rs`/`render.rs`; no config/grant; inert presentation.
- Config/grant: Web safe DOM Markdown subset, CSP/no raw HTML, allowlisted links, same-origin images, click-confirmed external HTTPS; custom TeX→MathML + tokenizer (caps/plain fallback). TUI `pulldown_cmark` width-neutral subset; math literal code-styled; code styled only, no language highlight; unclosed fences/raw HTML literal; controls stripped; previews/diagnostics retained.
- Observe/fail: Bad/unsupported math, money, code, unknown language or TeX stay literal, never execute/create DOM; unsafe image/link rejected; copy failure/fallback shown; TUI controls sanitized, frame/wrap bounded, no lost chars; not full CommonMark.
- Sources: [Web renderer](../../../crates/nxa-server/web/app.js), [TUI Markdown](../../../crates/nxa-tui/src/markdown.rs), [web_markdown.mjs](../../../crates/nxa-server/tests/web_markdown.mjs), [cov_render.rs](../../../crates/nxa-tui/tests/cov_render.rs).
- Selectors:
  - `node --test crates/nxa-server/tests/web_markdown.mjs crates/nxa-server/tests/web_code.mjs crates/nxa-server/tests/web_styles.mjs`
  - `cargo test -p nxa-tui --lib -- markdown`
  - `cargo test -p nxa-tui --test behavior -- cov_render`
  - `cargo test -p nxa-tui --test behavior -- cov_sanitize`
- SDK gap: If extracted, separate assets or validated views; host/client keeps CSP, sanitization, URL/image policy and basic Markdown/file previews usable. SDKs have no view contribution.

## 12. Agent profiles and mode changes (Normal/Build, ReadOnly/Plan) — retained, integrated

- Entry: TUI Tab cycles `plan` (`read_only`)/`build` (default) + ≤16 custom; Web next-task Read only/Plan vs Auto/Build; new submissions only. Server `profile` ≤1024 B label/scope, not role; stdio profile + enforced `read_only`; Task 26 named profiles/permission/approval policies unimplemented.
- Config/grant: Rev-2 `modes` `{id,label,read_only}` + `default_mode`. ReadOnly denies non-read and approval-required calls; Normal follows the selected execution policy. Interactive stdio supports approvals; a missing handler denies. `--strict-tools` selects Strict. Queue preserves the accepted mode; restore grants no authority.
- Observe/fail: Bad mode/profile/custom ID rejected; Server 400/409 invalid or queued/steer mismatch; ReadOnly write/exec Denied/NotStarted, no file; missing sandbox/model/credential or uncertain cleanup explicit. Planned Task 26: strict/development/unrestricted, Manual/Deny/external Auto, resolved constraints/inheritance.
- Sources: [model.rs](../../../crates/nxa-config/src/model.rs), [policy.rs](../../../crates/nxa-runtime/src/policy.rs).
- Selectors:
  - `cargo test -p nxa-config --test config_store -- mode`
  - `cargo test -p nxa-headless --test stdio -- read_only_submit_denies_mutation_without_an_approval_prompt`
  - `cargo test -p nxa-server --test behavior -- read_only_submission_denies_writes_and_is_part_of_submission_identity`
  - `cargo test -p nxa-runtime --lib -- development_automatic_writes_are_denied_in_read_only_runs`
  - `cargo test -p nxa-tui --lib -- composer_modes`
- SDK gap: Profile/constraint negotiation (role, model, narrowed tools/delegation, read-only/approval limits, effective mode, inheritance, future-only switch) + connection-bound decision provider, no human approval/hook bypass. Rust stdio hardcodes read-only `plan`; scoped HTTP only read-only submit.
