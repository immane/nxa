// Pure Goal policy: a test-selection problem with a machine-checkable answer.
// No process handles, tool calls, approvals or storage access.
import type { Outcome } from "./sdk/protocol.mts";

export type Spec = {
  objective: string;
  tests: { id: string; covers: string[] }[];
  maxTests: number;
  maxRuns: number;
  seconds: number;
  maxTokens?: number;
};
export type Attempt = {
  request: string;
  session: string;
  run?: string;
  outcome?: Outcome;
  tokens?: number | null;
  selection?: string[];
};
export type Goal = {
  version: 1;
  id: string;
  spec: Spec;
  deadline: number;
  phase: "paused" | "running" | "interrupted" | "cancelled" | "blocked" | "completed";
  attempts: Attempt[];
};

function valid(condition: unknown): asserts condition {
  if (!condition) throw new Error("invalid-goal");
}

function bounded(n: unknown, max: number) {
  return typeof n === "number" && Number.isSafeInteger(n) && n > 0 && n <= max;
}

function name(id: unknown) {
  return typeof id === "string" && /^[a-zA-Z0-9_-]{1,64}$/.test(id);
}

function fields(value: unknown, allowed: string) {
  valid(value && typeof value === "object" && !Array.isArray(value)
    && Object.keys(value).every(k => allowed.split(" ").includes(k)));
}

export function parseSpec(value: unknown): Spec {
  fields(value, "objective tests maxTests maxRuns seconds maxTokens");
  const spec = value as Spec;
  valid(typeof spec.objective === "string" && spec.objective.trim() && spec.objective.length <= 2048);
  valid(Array.isArray(spec.tests) && bounded(spec.tests.length, 64));
  const ids = new Set<string>();
  for (const test of spec.tests) {
    fields(test, "id covers");
    valid(name(test.id) && !ids.has(test.id));
    valid(Array.isArray(test.covers) && bounded(test.covers.length, 32) && test.covers.every(name));
    ids.add(test.id);
  }
  valid(bounded(spec.maxTests, ids.size) && bounded(spec.maxRuns, 16) && bounded(spec.seconds, 3600));
  valid(spec.maxTokens === undefined || bounded(spec.maxTokens, 10_000_000));
  valid(new TextEncoder().encode(JSON.stringify(spec)).length <= 16384);
  return spec;
}

// A malformed or invented selection contributes no evidence. The host only
// persists normalized IDs, never arbitrary model text or a completion claim.
export function selection(spec: Spec, text: string): string[] {
  let answer: unknown;
  try { answer = JSON.parse(text); } catch { return []; }
  const known = new Set(spec.tests.map(t => t.id));
  if (!Array.isArray(answer) || answer.length > known.size || new Set(answer).size !== answer.length
      || !answer.every(id => known.has(id))) return [];
  return answer.sort();
}

export function parseGoal(value: unknown): Goal {
  fields(value, "version id spec deadline phase attempts");
  const goal = value as Goal;
  valid(goal.version === 1 && name(goal.id) && bounded(goal.deadline, Number.MAX_SAFE_INTEGER));
  const spec = parseSpec(goal.spec);
  valid(["paused", "running", "interrupted", "cancelled", "blocked", "completed"].includes(goal.phase));
  valid(Array.isArray(goal.attempts) && goal.attempts.length <= spec.maxRuns);
  const requests = new Set<string>();
  for (const a of goal.attempts) {
    fields(a, "request session run outcome tokens selection");
    valid(name(a.request) && !requests.has(a.request) && name(a.session));
    requests.add(a.request);
    valid(a.run === undefined || name(a.run));
    if (a.outcome === undefined) {
      valid(a.selection === undefined && a.tokens === undefined);
      continue;
    }
    valid(a.run && ["completed", "failed", "refused", "cancelled", "limit-reached"].includes(a.outcome));
    valid(a.tokens === null || a.tokens === 0 || bounded(a.tokens, Number.MAX_SAFE_INTEGER));
    valid(Array.isArray(a.selection) && (a.outcome === "completed" || a.selection.length === 0));
    valid(JSON.stringify(selection(spec, JSON.stringify(a.selection))) === JSON.stringify(a.selection));
  }
  const last = goal.attempts.at(-1);
  // An incomplete last intent must never take the ordinary resume path,
  // even when a damaged checkpoint labels the objective paused.
  if (goal.phase === "paused") valid(!last || (last.outcome === "completed" && decision(goal) === "continue"));
  if (goal.phase === "running") valid(last && last.outcome === undefined);
  if (goal.phase === "completed") valid(decision(goal) === "verified");
  return goal;
}

function missing(spec: Spec, chosen: string[]) {
  const uncovered = new Set(spec.tests.flatMap(t => t.covers));
  for (const t of spec.tests) {
    if (chosen.includes(t.id)) for (const label of t.covers) uncovered.delete(label);
  }
  return [...uncovered];
}

export function decision({ attempts, spec }: Goal) {
  let atTokenLimit = false;
  if (spec.maxTokens !== undefined) {
    if (attempts.some(a => a.tokens == null)) return "usage-unknown";
    const total = attempts.reduce((n, a) => n + a.tokens!, 0);
    if (total > spec.maxTokens) return "token-limit";
    atTokenLimit = total === spec.maxTokens;
  }
  const last = attempts.at(-1);
  if (last?.outcome && last.outcome !== "completed") {
    return atTokenLimit ? "token-limit" : last.outcome;
  }
  const chosen = last?.selection;
  if (chosen && chosen.length <= spec.maxTests && !missing(spec, chosen).length) return "verified";
  if (attempts.length >= spec.maxRuns) return "run-limit";
  if (atTokenLimit) return "token-limit";
  const answers = attempts.filter(a => a.outcome === "completed").map(a => a.selection ?? []);
  if (chosen && answers.slice(0, -1).some(previous => previous.join(",") === chosen.join(",")))
    return "repeated-answer";
  const scores = answers.map(previous =>
    missing(spec, previous).length + Math.max(0, previous.length - spec.maxTests));
  if (scores.length >= 3 && Math.min(...scores.slice(-2)) >= Math.min(...scores.slice(0, -2)))
    return "no-progress";
  return "continue";
}

export function prompt({ spec, attempts }: Goal) {
  const last = attempts.filter(a => a.outcome === "completed").at(-1)?.selection;
  // Include the constraints on every round so a fresh session does not need
  // to restore the conversation or infer the objective from a summary.
  return [
    "Return ONLY a JSON array of distinct test IDs covering every listed label.",
    `Select at most ${spec.maxTests} tests. No tools. Do not run the tests.`,
    `Objective: ${spec.objective}`,
    `Candidates: ${JSON.stringify(spec.tests)}`,
    last ? `Revise the previous answer. Selected: ${last.length}. Missing labels: ${
      JSON.stringify(missing(spec, last))}.` : "",
  ].join("\n");
}
