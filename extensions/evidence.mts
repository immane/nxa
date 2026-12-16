// Deterministic acceptance checks for coding-goal evidence. Callers supply
// host-observed outcomes; model prose and reviewer opinions never satisfy a
// required command check.
export type Binding = {project: string; revision: string; verifier: string};
export type Observation = Binding & {
  run: string; call: string; status: "Succeeded" | "Failed" | "Denied" | string;
  effect: "KnownApplied" | "KnownNotApplied" | "Unknown" | string;
  evidence: "HostObserved" | "ModelReported" | string; truncated: boolean;
};
export type Criteria = {
  version: 1; project: string; revision: string;
  checks: {id: string; verifier: string}[];
};
export type Review = {project: string; revision: string; run: string; verdict: "pass" | "fail"; checkId: string};

function valid(condition: unknown): asserts condition {
  if (!condition) throw new Error("invalid-criteria-or-evidence");
}
function id(value: unknown) {
  return typeof value === "string" && /^[a-zA-Z0-9_.:-]{1,96}$/.test(value);
}
export function parseCriteria(value: unknown): Criteria {
  valid(value && typeof value === "object" && !Array.isArray(value));
  const c = value as Criteria;
  valid(Object.keys(c).every(k => ["version", "project", "revision", "checks"].includes(k)));
  valid(c.version === 1 && id(c.project) && id(c.revision) && Array.isArray(c.checks) && c.checks.length > 0 && c.checks.length <= 32);
  const ids = new Set<string>();
  for (const check of c.checks) {
    valid(Object.keys(check).every(k => ["id", "verifier"].includes(k)) && id(check.id) && id(check.verifier));
    valid(!ids.has(check.id));
    ids.add(check.id);
  }
  return c;
}
export function verify(criteria: Criteria, observations: Observation[], reviews: Review[] = []) {
  if (observations.length > 64 || reviews.length > 32) return {passed: false as const, reason: "evidence-limit"};
  const missing: string[] = [];
  for (const check of criteria.checks) {
    const evidence = observations.filter(o => o.verifier === check.verifier
      && o.project === criteria.project && o.revision === criteria.revision);
    if (!evidence.some(o => id(o.run) && id(o.call) && o.status === "Succeeded"
      && o.effect === "KnownApplied" && o.evidence === "HostObserved" && !o.truncated)) {
      missing.push(check.id);
    }
  }
  const reviewsValid = reviews.every(r => r.project === criteria.project
    && r.revision === criteria.revision && id(r.run) && id(r.checkId)
    && criteria.checks.some(c => c.id === r.checkId));
  if (!reviewsValid) return {passed: false as const, reason: "stale-or-unbound-review"};
  if (missing.length) return {passed: false as const, reason: "missing-check", missing};
  const failedReview = reviews.find(r => r.verdict === "fail");
  if (failedReview) return {passed: false as const, reason: "review-failed", check: failedReview.checkId};
  return {passed: true as const, checks: criteria.checks.map(c => c.id)};
}
