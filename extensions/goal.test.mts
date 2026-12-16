import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { decision, parseGoal, parseSpec, selection } from "./goal.mts";
import type { Goal } from "./goal.mts";
import { exclusive, load, privateDirectory } from "./state.mts";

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
