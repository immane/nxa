# i18n follow-up review: live deployment and smoke-test lessons

**Date:** 2026-12-26

**Code baseline:** No nxa product code was changed for this review. The subject
is the second live coding session on the Raspberry Pi Zero W (`world-box`
project), titled `Add i18n to the whole game with English as the default
language`, following the first game-build session reviewed in
[Provider timeout incident review](PROVIDER_TIMEOUT_INCIDENT_REVIEW_2026-12-26.md).

**Scope:** Engineering results and metrics are recorded in the
[Pi Zero W live-session measurements](../measurements.md#i18n-follow-up-2026-12-26)
and [evidence snapshot](../tasks/evidence/pi-zero-w-i18n-session-2026-12-26.json).
This document records the separate operational experiences and problems found
during that follow-up, with recommendations. No product code, Pi
configuration, or test-device state was changed while preparing this review.

## 1. Summary

The i18n work itself completed and verified on test ports, but the follow-up
exposed two concrete delivery/testing problems:

1. **"Completed" was reported while production was not serving the new build.**
   Run `r95c9b6a74d64dfc-1` completed at 22:28:59 after testing ports 8078/8079,
   yet live port 8080 still ran the pre-i18n process (PID 14381, started
   ~19:35). New static files on disk referenced `/i18n.js`, which the old
   process answered with `404 text/plain`; browsers refused execution under
   strict MIME checking. A user-requested follow-up run
   (`r95c9b6a74d64dfc-2`, user text `帮我重启吧`) restarted the unit and
   verified the live English service (PID 4549).
2. **A smoke test hung for about 32 minutes and required two manual kills.**
   `node /tmp/smoke_client.js 2>&1 | head -60` ran from 21:11:28 with ~51% CPU
   and no exit because the fake DOM stubbed `window.setTimeout` but the app's
   polling loop used Node's real global `setTimeout`; `| head -60` waited for
   EOF and produced no progress. nxa's default 1-hour per-tool timeout meant
   it would have remained stuck until ~22:11 without operator intervention.

A smaller observation is that the i18n helper/test scripts live only in `/tmp`
and there is no repository test enforcing translation-key parity.

## 2. Finding 1 — verification only on alternate ports, stale live service

### Timeline and evidence

| Time (CST) | Observation |
| --- | --- |
| 19:35 (approx) | Pre-i18n `worldbox` service started as PID 14381 on `0.0.0.0:8080`. |
| 21:54–22:01 | New Web assets (`web/i18n.js`, `index.html`, `app.js`, `styles.css`) and README written to disk. |
| 22:24:28 | Rebuilt `worldbox` binary written to disk (310,580 B). |
| 22:28:59 | Run `r95c9b6a74d64dfc-1` ends `Completed` (289 turns, 397 calls, 2h32m52s) after checks on test ports 8078/8079. |
| 22:34 | Live 8080 still PID 14381: `GET /` returned the new 25,487 B `index.html`, `/app.js` returned 191,818 B JavaScript, but `/i18n.js` returned `404 Not Found`, `Content-Type: text/plain`, `X-Content-Type-Options: nosniff`. |
| 22:34:04–22:35:06 | User reported browser error: `Refused to execute script from 'http://192.168.31.30:8080/i18n.js' because its MIME type ('text/plain') is not executable, and strict MIME type checking is enabled.` |
| 22:33:44–22:36:41 | User submitted `帮我重启吧`; run `r95c9b6a74d64dfc-2` ran `deploy/start.sh`, got `[microcosm] healthy on http://0.0.0.0:8080/`, new PID 4549; `/i18n.js` returned `200 OK`, `application/javascript; charset=utf-8` (21,708 B); `/api/state?lang=en` and `lang=zh` returned localized English/Chinese names and event text. Run 2 completed in 177,168 ms (7 turns, 6 calls). |

### Root cause and judgment

- The new `server.cpp` already had correct `.js` MIME handling and allowed
  `/i18n.js` (verified on test ports 8078/8079: `200`, JavaScript).
- The completion check validated a separate test instance and never restarted
  the production `microcosm-world` unit on 8080. Because static files are read
  from disk per request independently of the running binary, the live site
  entered a split state: new HTML/JS on disk, old server allowlist in memory.
- `Completed` on the run level described the agent's own checks, not the
  deployed endpoint. This is a delivery-acceptance gap, not a translation or
  MIME implementation bug.
- Restarting loses the in-memory world (there is no save/load), so restarting
  production should be treated as an explicit delivery step, not an implied
  side effect.

### Recommendations

| ID | Priority | Recommendation | Validation |
| --- | --- | --- | --- |
| R1 | P1 | For any change that touches server code or static assets, require a delivery checklist against the **actual production bind port**: restart the unit, confirm new PID/start time, verify `/`, key assets (including JavaScript MIME), `/health`, default language, and the `lang` switch. Do not accept completion from alternate test ports alone. | A repeat delivery shows PID changed, `/i18n.js` 200 `application/javascript`, and `/api/state?lang=en/zh` localized without user intervention. |
| R2 | P2 | Prefer a single `deploy/verify.sh` (or scripted check) in the project that restarts and verifies `127.0.0.1:8080` + prints the service PID and headers; keep it as the final acceptance step for future deployments. | Running the script after a rebuild detects stale processes and wrong MIME before handoff. |

## 3. Finding 2 — hung smoke test (real timers, no exit, 1-hour tool timeout)

### Timeline and evidence

| Time (CST) | Observation |
| --- | --- |
| 21:11:28 | Turn `t...-1-235` completes; tool call `c...-1-340` starts `node /tmp/smoke_client.js 2>&1 \| head -60`. |
| 21:43:34 | `node` PID 30180 has run **32m06s** at ~50–51% CPU and 61 MB RSS, state `R`; no output returned. Next dispatch is blocked (inter-turn gap 1,926 s after turn 235). |
| 21:43:34 | First manual kill (user-authorized operator action) ends PID 30180; tool returns and model continues. |
| 21:43:53–21:44:46 | Model patches `smoke_client.js` (`makeCtx`) and reruns the same command; new node PID 32224 still spins (~47% CPU for ~39 s) and is killed a second time. |
| 21:44:46+ | Tool result includes only `[terrain] painted in 16824.0ms`; the model then wraps reruns with `timeout 120 node /tmp/smoke_client.js ...` and subsequent smoke runs are bounded. |
| Whole run | 9 `smoke_client` command invocations, 12 headless Chromium runs, 11 `make`/`g++` commands, 17 failed tool outcomes (not all failures were hangs). |

### Root cause

- The fake-DOM harness stubbed `window.setTimeout`, `window.setInterval`, and
  `window.requestAnimationFrame` as no-ops, but `web/app.js`'s polling loop
  calls bare `setTimeout(loop, 320)` (`app.js` around line 1181), which resolves
  to Node's real global timer in `vm.runInThisContext`.
- The stub `fetch` always succeeded from `/tmp/smoke_*.json`, so polling and
  canvas rendering ran forever in a fake DOM.
- The harness printed fewer than 60 lines and lacked `process.exit(0)`; `head
  -60` waited for EOF, so the shell pipeline never returned.
- nxa's `tool_timeout_seconds` default is 3,600 s (1 hour); without the manual
  kills, the run would have stalled until ~22:11:28.

### Judgment and recommendations

The agent recovered once the result returned (patch + `timeout 120` wrapper), so
this did not corrupt state; the cost was ~32 minutes of idle wall time and two
operator interventions. Test harnesses on constrained devices should fail fast
and be externally bounded rather than relying on `head`/EOF behavior.

| ID | Priority | Recommendation | Validation |
| --- | --- | --- | --- |
| R3 | P1 | Wrap generated tests/scripts in an external deadline (e.g. `timeout 120s`), avoid pipelines whose completion depends on EOF (`\| head -N` after an unbounded process), stub **all** timer globals including global `setTimeout`/`setInterval`, and call `process.exit(0)` after printing results. | A fake-DOM smoke test either exits within its bound or fails visibly in ≤120 s; no pipeline can wait forever. |
| R4 | P2 | Consider harness-level visibility for long-running tool calls on slow devices: surface elapsed tool time and allow easier cancellation; review whether the 1-hour per-tool default should stay for smoke/test commands. | A hung test command becomes visible/cancellable without external SSH kills; intentional long builds still allowed. |

## 4. Smaller observations and follow-ups

- **i18n source-string coupling:** `web/i18n.js` and `src/i18n.cpp` use
  gettext-style Chinese msgids as keys, with 280 English entries + 88 static
  Chinese fallbacks. The generation check reported 277 `app.js` keys, 0
  missing, but `/tmp/gen_i18n_js.py` and `/tmp/smoke_client.js` are not in the
  project. Add a repository key-parity check (and optionally extract strings
  from a single source) before future text edits.
- **Build and resource cost:** changing Makefile flags to `-O3 -pipe` made a
  full `make clean && make -j2` take about 10 minutes on the single-core Zero W
  and kept swap near full (already observed at ~99 of 100 MiB used in the first
  session); avoid unnecessary full rebuilds on-device or build release binaries
  elsewhere where possible.
- **Service lifecycle:** the live game runs as a transient `systemd --user`
  unit `microcosm-world` with `Restart=always`, not boot-enabled. After reboot
  it must be relaunched with `deploy/start.sh`, and any restart resets the
  in-memory world. `deploy/microcosm.service` remains available if boot
  persistence is desired.
- **Showcase state:** README was updated for the English-default build before
  the live restart; screenshots and the local desktop archive were not
  refreshed as part of this follow-up.

## 5. Sources and limitations

- Read-only SSH inspection of the Pi: `tui-runtime.log`, the session
  `events.jsonl`, `ps`/`/proc` observations, HTTP headers/API responses from
  `127.0.0.1:8080` and test ports, and file metadata under
  `/home/pi/Development/python/world-box`.
- Two manual `kill` operations on hung `node /tmp/smoke_client.js` processes
  (PIDs 30180 and 32224) were performed after operator authorization; they are
  external interventions and not part of the model-driven run's own tool calls.
- One follow-up session; no controlled multi-session benchmark; translation
  quality was checked by scripted key parity, HTTP and headless DOM sampling,
  not human proofreading of every string.
- The live-service verification snapshot was collected at 22:34–22:37 CST
  after run `r95c9b6a74d64dfc-2` restarted the unit.
