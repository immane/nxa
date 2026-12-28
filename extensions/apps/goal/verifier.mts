// Bounded bridge from host-observed runtime tool outcomes to versioned
// acceptance evidence. Model prose, reviewer claims and missing outcomes are
// never promoted into evidence here.
import { verify } from "./evidence.mts";
import type { Criteria, Observation, Review } from "./evidence.mts";

export type RuntimeToolOutcome = {
  project: string;
  revision: string;
  verifier: string;
  run: string;
  call: string;
  status: string;
  effect: string;
  evidence: string;
  truncated: boolean;
};

export function observationFromOutcome(outcome: RuntimeToolOutcome): Observation {
  return {
    project: outcome.project,
    revision: outcome.revision,
    verifier: outcome.verifier,
    run: outcome.run,
    call: outcome.call,
    status: outcome.status,
    effect: outcome.effect,
    evidence: outcome.evidence,
    truncated: outcome.truncated,
  };
}

export function verifyRuntimeOutcomes(
  criteria: Criteria,
  outcomes: readonly RuntimeToolOutcome[],
  reviews: readonly Review[] = [],
  authorizedReviewGrants: readonly string[] = [],
) {
  return verify(criteria, outcomes.map(observationFromOutcome), [...reviews], authorizedReviewGrants);
}
