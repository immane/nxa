import assert from "node:assert/strict";
import {test} from "node:test";
import {parseCriteria, verify} from "./evidence.mts";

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

test("separate reviewer evidence is bound and cannot override missing checks", () => {
  const review = {project: "nxa", revision: "abc123", run: "r2", checkId: "tests", verdict: "pass" as const};
  assert.equal(verify(criteria, [evidence], [review]).passed, true);
  assert.equal(verify(criteria, [], [review]).passed, false);
  assert.equal(verify(criteria, [evidence], [{...review, revision: "old"}]).passed, false);
  assert.equal(verify(criteria, [evidence], [{...review, verdict: "fail"}]).passed, false);
  assert.throws(() => parseCriteria({...criteria, modelSaidDone: true}));
});
