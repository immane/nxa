import assert from "node:assert/strict";
import {test} from "node:test";
import {parseCriteria, verify} from "../evidence.mts";

const criteria = parseCriteria({version: 1, project: "nxa", revision: "abc123", checks: [{id: "tests", verifier: "cargo-test"}]});
const evidence = {
  project: "nxa", revision: "abc123", verifier: "cargo-test", run: "r1", call: "c1",
  status: "Succeeded", effect: "KnownApplied", evidence: "HostObserved", truncated: false,
};

test("model reports, truncated results and stale revisions cannot satisfy a check", () => {
  assert.equal(verify(criteria, [{...evidence, evidence: "ModelReported"}]).passed, false);
  assert.equal(verify(criteria, [{...evidence, truncated: true}]).passed, false);
  assert.equal(verify(criteria, [{...evidence, status: "Denied"}]).passed, false);
  assert.equal(verify(criteria, [{...evidence, revision: "old"}]).passed, false);
  assert.deepEqual(verify(criteria, [evidence]), {passed: true, checks: ["tests"]});
});

test("separate authorized reviewer evidence is bound and cannot override missing checks", () => {
  const authorization = {grant: "review-grant-1", reviewer: "independent-reviewer"};
  const review = {project: "nxa", revision: "abc123", run: "r2", checkId: "tests",
    verdict: "pass" as const, authorization};
  const grants = ["review-grant-1"];
  assert.equal(verify(criteria, [evidence], [review], grants).passed, true);
  assert.equal(verify(criteria, [], [review], grants).passed, false);
  assert.equal(verify(criteria, [evidence], [review]).passed, false);
  assert.equal(verify(criteria, [evidence], [review], ["other-grant"]).passed, false);
  assert.equal(verify(criteria, [evidence], [{...review, revision: "old"}], grants).passed, false);
  assert.equal(verify(criteria, [evidence], [{...review, verdict: "fail"}], grants).passed, false);
  assert.equal(verify(criteria, [evidence], [{...review, verdict: "unknown" as "pass"}], grants).passed, false);
  assert.equal(verify(criteria, [evidence], [{...review, project: "other"}], grants).passed, false);
  assert.equal(verify(criteria, [evidence], [{...review, checkId: "unknown"}], grants).passed, false);
  assert.equal(verify(criteria, [evidence],
    [{...review, authorization: {...authorization, reviewer: "bad/id"}}], grants).passed, false);
  assert.equal(verify(criteria, [evidence],
    [{...review, authorization: null as unknown as typeof authorization}], grants).passed, false);
  assert.equal(verify(criteria, [evidence], [{...review, extra: true} as typeof review], grants).passed, false);
  for (const bad of [
    {...review, authorization: {...authorization, extra: true}},
    {...review, authorization: "grant"},
    {...review, authorization: []},
    null,
    "x",
  ]) {
    assert.deepEqual(verify(criteria, [evidence], [bad as unknown as typeof review], grants),
      {passed: false, reason: "stale-or-unbound-review"});
  }
  assert.equal(verify(criteria, [evidence], [review, {...review, verdict: "fail"}], grants).passed, false);
  assert.throws(() => parseCriteria({...criteria, modelSaidDone: true}));
});

test("interrupted verification and failed checks cannot be overridden by a passing review", () => {
  const authorization = {grant: "review-grant-2", reviewer: "reviewer-two"};
  const review = {project: "nxa", revision: "abc123", run: "r3", checkId: "tests",
    verdict: "pass" as const, authorization};
  const interrupted = {...evidence, status: "Interrupted", effect: "Unknown", evidence: "Uncertain"};
  assert.equal(verify(criteria, [interrupted], [review], ["review-grant-2"]).passed, false);
  assert.equal(verify(criteria, [evidence], [{...review, checkId: "tests"}],
    ["review-grant-2"]).passed, true);
  const failedCriteria = parseCriteria({...criteria,
    checks: [{id: "tests", verifier: "cargo-test"}, {id: "lint", verifier: "linter"}]});
  assert.equal(verify(failedCriteria, [evidence], [review], ["review-grant-2"]).passed, false);
});

test("stale, wrong-binding and model-asserted observations cannot satisfy a check", () => {
  for (const patch of [
    {project: "other"}, {revision: "old"}, {verifier: "other"}, {run: "bad/id"}, {call: ""},
    {status: "Failed"}, {status: "Denied"}, {status: "Interrupted"},
    {effect: "KnownNotApplied"}, {effect: "Unknown"}, {effect: "NotStarted"},
    {evidence: "ModelReported"}, {evidence: "Uncertain"}, {evidence: "PluginReported"},
    {truncated: true}, {truncated: null}, {truncated: 0},
  ]) {
    assert.equal(verify(criteria, [{...evidence, ...patch}]).passed, false, JSON.stringify(patch));
  }
  const missingTruncated = {...evidence} as Record<string, unknown>;
  delete missingTruncated.truncated;
  assert.deepEqual(verify(criteria, [missingTruncated as typeof evidence]),
    {passed: false, reason: "missing-check", missing: ["tests"]});
  assert.equal(verify(criteria, []).passed, false);
  assert.equal(verify(criteria, [evidence, {...evidence, call: "c2"}], []).passed, true);
});

test("criteria and evidence limits fail closed under unknown versions or shapes", () => {
  assert.throws(() => parseCriteria({...criteria, version: 2}));
  assert.throws(() => parseCriteria({...criteria, extra: true}));
  assert.throws(() => parseCriteria({...criteria, checks: []}));
  assert.deepEqual(verify({...criteria, checks: []}, [evidence]),
    {passed: false, reason: "invalid-criteria"});
  assert.deepEqual(verify({} as unknown as typeof criteria, [evidence]),
    {passed: false, reason: "invalid-criteria"});
  assert.throws(() => parseCriteria({...criteria,
    checks: [criteria.checks[0], criteria.checks[0]]}));
  assert.throws(() => parseCriteria({...criteria,
    checks: Array.from({length: 33}, (_, i) => ({id: `c${i}`, verifier: "v"}))}));
  assert.equal(verify(criteria, Array.from({length: 65}, () => evidence)).passed, false);
  assert.equal(verify(criteria, [evidence],
    Array.from({length: 33}, () => ({project: "nxa", revision: "abc123", run: "r",
      checkId: "tests", verdict: "pass" as const}))).passed, false);
});
