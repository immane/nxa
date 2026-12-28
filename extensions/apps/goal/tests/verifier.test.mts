import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { parseCriteria } from "../evidence.mts";
import { observationFromOutcome, verifyRuntimeOutcomes } from "../verifier.mts";
import type { RuntimeToolOutcome } from "../verifier.mts";

const fixture = JSON.parse(readFileSync(
  new URL("../../../protocol/fixtures/verifier-outcomes.json", import.meta.url), "utf8"));

test("runtime coding-verifier outcomes map only host-observed success to evidence", () => {
  const criteria = parseCriteria(fixture.criteria);
  const base = fixture.outcome as RuntimeToolOutcome;
  for (const [name, names] of Object.entries(fixture.cases as Record<string, string[]>)) {
    const outcomes = names.map(variant => ({
      ...base,
      ...(fixture.variants as Record<string, Partial<RuntimeToolOutcome>>)[variant],
    }));
    const result = verifyRuntimeOutcomes(criteria, outcomes);
    assert.equal(result.passed, name === "passed", `${name}: ${JSON.stringify(result)}`);
  }
  const mapped = observationFromOutcome(base);
  assert.deepEqual(mapped, {
    project: "nxa", revision: "abc123", verifier: "coding_verify",
    run: "run-one", call: "call-one", status: "Succeeded",
    effect: "KnownApplied", evidence: "HostObserved", truncated: false,
  });
  const missingTruncated = {...base} as Record<string, unknown>;
  delete missingTruncated.truncated;
  assert.equal(verifyRuntimeOutcomes(criteria, [missingTruncated as unknown as RuntimeToolOutcome]).passed, false);
  const review = {project: "nxa", revision: "abc123", run: "review-run", checkId: "tests",
    verdict: "pass" as const, authorization: {grant: "review-grant", reviewer: "reviewer-one"}};
  assert.equal(verifyRuntimeOutcomes(criteria, [base], [review], ["review-grant"]).passed, true);
  assert.equal(verifyRuntimeOutcomes(criteria, [base], [review], ["other-grant"]).passed, false);
  assert.deepEqual(
    verifyRuntimeOutcomes({...criteria, checks: []}, [base]),
    {passed: false, reason: "invalid-criteria"},
  );
});
