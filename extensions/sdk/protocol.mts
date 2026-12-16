// Experimental single-session, text-only profile of docs/contracts/07-extension-control.md.
// No process or browser dependencies. Never expose raw frames to a policy.
export type Frame = Record<string, unknown>;
export type Outcome = "completed" | "failed" | "refused" | "cancelled" | "limit-reached";
export type Observation =
  | { type: "run-started"; run: string }
  | { type: "context-reduced"; run: string }
  | { type: "usage"; run: string; tokens: number | null }
  | { type: "run-finished"; run: string; outcome: Outcome };
export type Result = { run: string; outcome: Outcome; text: string; tokens: number | null; seq: number };
export type Session = {
  readonly id: string;
  run(request: string, input: string, observe: (event: Observation) => void): Promise<Result>;
};

export class ControlError extends Error {
  readonly code: "protocol" | "unsupported" | "interrupted" | "rejected" | "limit";
  constructor(code: ControlError["code"]) {
    super(code);
    this.code = code;
  }
}

export function check(condition: unknown): asserts condition {
  if (!condition) throw new ControlError("protocol");
}

export function object(value: unknown): Frame {
  check(value !== null && typeof value === "object" && !Array.isArray(value));
  return value as Frame;
}

export function identifier(value: unknown): string {
  check(typeof value === "string" && /^[a-zA-Z0-9_-]{1,64}$/.test(value));
  return value;
}

export function ready(frame: Frame, root: string) {
  check(frame.kind === "ready" && frame.protocol === 1);
  const workspace = object(frame.workspace);
  check(workspace.root === root && workspace.execution === "local");
  const features = frame.capabilities;
  check(Array.isArray(features) && features.every(f => typeof f === "string"));
  if (!["sessions", "submit", "submit-read-only", "cancel", "snapshot"].every(f => features.includes(f))) {
    throw new ControlError("unsupported");
  }
  check(object(frame.limits).max_frame_bytes === 1_048_576);
}

// Runtime data can be dropped *before* sequence allocation. Even a contiguous
// stream needs the final snapshot before its text is usable as evidence.
export function confirm(frame: Frame, session: string, result: Result) {
  check(frame.kind === "reply" && frame.id === "snapshot" && frame.reply === "accepted");
  const s = object(frame.result);
  check(s.session === session && s.run === result.run && s.lifecycle === "finalized"
    && s.outcome === result.outcome && s.last_sequence === result.seq && s.content_truncated === false
    && Array.isArray(s.pending_approvals) && !s.pending_approvals.length
    && Array.isArray(s.known_outcomes) && !s.known_outcomes.length);
}

export function accepted(frame: Frame, id: string, model: string): Frame {
  check(frame.kind === "reply" && frame.id === id);
  if (frame.reply !== "accepted") throw new ControlError("rejected");
  const result = object(frame.result);
  check(result.model === model);
  return result;
}

// v1 does not order a reply relative to its events. Buffer only the small
// projected observations until both run identities and the request agree.
export async function collect(
  next: () => Promise<Frame>, session: string, model: string, request: string,
  observe: (event: Observation) => void,
): Promise<Result> {
  let run: string | undefined;
  let adopted = false;
  let sequence = 0;
  let turn: string | undefined;
  let validated = false;
  let text = "";
  let tokens: number | null = null;
  let finished: Result | undefined;
  const pending: Observation[] = [];
  function publish(event: Observation) {
    if (adopted) observe(event);
    else if (pending.length < 128) pending.push(event);
    else throw new ControlError("limit");
  }
  while (!adopted || !finished) {
    const frame = await next();
    if (frame.kind === "reply") {
      check(!adopted);
      const id = identifier(accepted(frame, request, model).run);
      check(!run || id === run);
      run = id;
      adopted = true;
      pending.forEach(observe);
      continue;
    }
    check(!finished && frame.kind === "event" && frame.session === session);
    run ??= identifier(frame.run);
    check(frame.run === run && frame.seq === sequence);
    const p = object(frame.payload);
    check((sequence === 0) === (p.type === "run-started"));
    if (++sequence > 4096) throw new ControlError("limit");
    switch (p.type) {
      case "run-started":
        check(p.request === request);
        publish({ type: p.type, run });
        break;
      case "context-reduced":
        publish({ type: p.type, run });
        break;
      case "model-request-started":
        // This profile verifies a single response. Never concatenate tool
        // turns, summary output, or discarded/retried drafts into evidence.
        check(!turn && p.purpose === "task");
        turn = identifier(p.turn);
        break;
      case "model-request-finished":
        check(turn && p.turn === turn && !validated);
        validated = p.response_validated === true;
        break;
      case "assistant-text":
        check(turn && p.turn === turn && typeof p.text === "string");
        if (text.length + p.text.length > 8192) throw new ControlError("limit");
        text += p.text;
        break;
      case "usage":
        check(p.finality === "Provisional" || p.finality === "Final");
        if (p.finality === "Final") {
          const a = p.input, b = p.output;
          tokens = typeof a === "number" && typeof b === "number" && a >= 0 && b >= 0
            && Number.isSafeInteger(a) && Number.isSafeInteger(b) && Number.isSafeInteger(a + b)
            ? a + b : null;
          publish({ type: p.type, run, tokens });
        }
        break;
      case "run-finished": {
        const outcome = p.outcome;
        check(outcome === "completed" || outcome === "failed" || outcome === "refused"
          || outcome === "cancelled" || outcome === "limit-reached");
        check(p.persistence === "Ephemeral" && p.persistence_error === null);
        check(outcome !== "completed" || (validated && p.error === null));
        finished = { run, outcome, text: outcome === "completed" ? text : "", tokens, seq: sequence - 1 };
        publish({ type: p.type, run, outcome });
        break;
      }
      default:
        // Includes approvals, tool activity, reasoning and unknown future events.
        throw new ControlError("unsupported");
    }
  }
  return finished;
}
