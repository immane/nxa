import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { decision, parseGoal, parseSpec, prompt, selection } from "../goal.mts";
import type { Goal } from "../goal.mts";
import { exclusive, load, privateDirectory } from "../state.mts";

const spec = parseSpec({
  objective: "Cover the release checks with one suite.",
  tests: [{ id: "api", covers: ["http"] }, { id: "web", covers: ["ui"] },
    { id: "both", covers: ["http", "ui"] }],
  maxTests: 1, maxRuns: 4, seconds: 120,
});

function after(...answers: string[]): Goal {
  return { version: 1, id: "goal", phase: "paused", deadline: Date.now() + 120000, spec,
    attempts: answers.map((text, i) => ({ session: "s", request: `q${i}`, run: `r${i}`,
      outcome: "completed", tokens: 10, selection: selection(spec, text) })) };
}

test("completion requires unique known IDs, full coverage and the selection bound", () => {
  for (const text of ["DONE", '["both","both"]', '["both","fake"]', '["api","web"]',
    '["api"]', '{"phase":"completed"}', '["/goal resume"]']) {
    assert.equal(decision(after(text)), "continue");
    assert.throws(() => parseGoal({ ...after(text), phase: "completed" }));
  }
  assert.equal(decision(after('["both"]')), "verified");
  assert.throws(() => parseSpec({ ...spec, approve: true }));
  assert.throws(() => parseSpec({ ...spec, tests: [spec.tests[0], spec.tests[0]] }));
  assert.throws(() => parseGoal({ ...after(), version: 2 }));
});

test("no-progress, cycles, run and observed-token budgets survive reload", () => {
  assert.equal(decision(after('["api"]', '["web"]', '["api"]')), "repeated-answer");
  assert.equal(decision(after('["api"]', '["web"]', '["api","web"]')), "no-progress");
  const g = after('["api"]');
  g.phase = "blocked";
  g.spec = { ...spec, maxRuns: 1 };
  assert.equal(decision(parseGoal(g)), "run-limit");
  g.spec = { ...spec, maxTokens: 10 };
  assert.equal(decision(parseGoal(g)), "token-limit");
  g.attempts[0].tokens = null;
  assert.equal(decision(parseGoal(g)), "usage-unknown");

  // Per-attempt final accounting: exact limit can finish; any unknown attempt
  // blocks and overshoot cannot pass; hard-spend fields are not accepted.
  const exact = after('["both"]');
  exact.spec = { ...spec, maxTokens: 10 };
  exact.phase = "completed";
  assert.equal(decision(parseGoal(exact)), "verified");
  exact.spec = { ...spec, maxTokens: 9 };
  assert.equal(decision(exact), "token-limit");
  exact.attempts[0].tokens = null;
  assert.equal(decision(exact), "usage-unknown");
  for (const field of ["hardMaxTokens", "maxCostUsd", "reservation"]) {
    assert.throws(() => parseSpec({ ...spec, [field]: 100 }));
  }
});

test("non-completed context attempts do not poison repeat or no-progress decisions", () => {
  const contextSpec = parseSpec({
    objective: "Select tests after context rotation.",
    tests: [{id: "unit", covers: ["cli"]}, {id: "all", covers: ["cli", "web"]}],
    maxTests: 1, maxRuns: 3, seconds: 60,
  });
  const rotated = parseGoal({
    version: 1, id: "goal", phase: "blocked", deadline: Date.now() + 60_000, spec: contextSpec,
    attempts: [
      {request: "context-1", session: "old", run: "old-run", outcome: "limit-reached",
        tokens: 10, selection: []},
      {request: "q2", session: "new", run: "r2", outcome: "completed",
        tokens: 10, selection: []},
    ],
  });
  assert.equal(decision(rotated), "continue");
  assert.match(prompt(rotated), /Missing labels/);
  const onlyContext = parseGoal({
    version: 1, id: "goal", phase: "blocked", deadline: Date.now() + 60_000, spec: contextSpec,
    attempts: [{request: "context-1", session: "old", run: "old-run", outcome: "limit-reached",
      tokens: 10, selection: []}],
  });
  assert.doesNotMatch(prompt(onlyContext), /Revise the previous answer/);
  const atCeiling = parseGoal({
    version: 1, id: "goal", phase: "blocked", deadline: Date.now() + 60_000,
    spec: {...contextSpec, maxTokens: 10},
    attempts: [{request: "context-1", session: "old", run: "old-run", outcome: "limit-reached",
      tokens: 10, selection: []}],
  });
  assert.equal(decision(atCeiling), "token-limit");
});

test("a charged but unsettled last intent cannot be restored as paused", () => {
  const g = after();
  g.attempts.push({ session: "s", request: "q0" });
  assert.throws(() => parseGoal(g));
  g.phase = "running";
  assert.equal(parseGoal(g).attempts[0].outcome, undefined);
});

test("one writer, private state, no stale lock theft or symlink restore", async t => {
  const dir = privateDirectory(mkdtempSync(join(tmpdir(), "nxa-goal-")));
  t.after(() => rmSync(dir, { recursive: true }));
  await exclusive(dir, async save => {
    save(after('["api"]'));
    await assert.rejects(exclusive(dir, async () => assert.fail()), /EEXIST/);
    assert.equal(load(dir).attempts.length, 1);
    save({ ...after('["api"]', '["both"]'), phase: "completed" });
  });
  assert.equal(decision(load(dir)), "verified");
  writeFileSync(join(dir, "writer.lock"), "0");
  await assert.rejects(exclusive(dir, async () => assert.fail()), /EEXIST/);
  const other = mkdtempSync(join(dir, "other-"));
  const path = join(dir, "goal.json");
  symlinkSync(path, join(other, "goal.json"));
  assert.throws(() => load(other));
  assert.doesNotMatch(readFileSync(path, "utf8"), /allow-run/);
});
