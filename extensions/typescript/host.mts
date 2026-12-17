import { randomUUID } from "node:crypto";
import { lstatSync, mkdtempSync, rmdirSync } from "node:fs";
import { isAbsolute, join } from "node:path";
import { createInterface } from "node:readline";
import { decision, parseSpec, prompt, selection } from "./goal.mts";
import type { Attempt, Goal } from "./goal.mts";
import { exclusive, load, privateDirectory, readJson } from "./state.mts";
import { ControlError } from "./sdk/protocol.mts";
import { withSession } from "./sdk/stdio.mts";
import type { Launch } from "./sdk/stdio.mts";

// Static registration only. No manifest can supply code, additional actions,
// a binary path, credentials, or the user's consent.
const command = "/goal";

function show(goal: Goal) {
  const { id, phase, attempts, deadline } = goal;
  const last = attempts.at(-1);
  console.log(JSON.stringify({ id, phase, deadline, runs: attempts.length,
    request: last?.request, run: last?.run, outcome: last?.outcome,
    reason: phase === "blocked" ? decision(goal) : undefined,
    selection: phase === "completed" ? last?.selection : undefined }));
}

function requireInput(condition: unknown): asserts condition {
  if (!condition) throw new Error("invalid-command");
}

async function activate(goal: Goal, launch: Launch, save: (goal: Goal) => void, rotateOnce = false) {
  const stop = new AbortController();
  let paused = false;
  let rotatePending = rotateOnce;
  const pause = () => {
    if (!paused) console.error("Pause requested; finishing the current run.");
    paused = true;
  };
  const cancel = () => stop.abort("cancelled");
  const duration = goal.deadline - Date.now();
  requireInput(duration > 0 && duration <= goal.spec.seconds * 1000);
  const expires = performance.now() + duration;
  const timer = setTimeout(() => stop.abort("expired"), duration);
  const expired = () => Date.now() >= goal.deadline || performance.now() >= expires;
  process.on("SIGINT", pause);
  process.on("SIGTERM", cancel);
  // Only a local operator's terminal supplies commands. Never use model text.
  // Handle Ctrl-C in the host instead of signalling the whole foreground
  // process group (including the child that should finish a paused run).
  const terminal = process.stdin.isTTY
    ? createInterface({ input: process.stdin, output: process.stderr, terminal: true })
    : undefined;
  terminal?.on("SIGINT", pause);
  terminal?.on("line", line => {
    if (line === "/goal pause") pause();
    if (line === "/goal cancel") cancel();
    if (line === "/goal status") show(goal);
  });
  try {
    await withSession(launch, stop.signal, async session => {
      while (!paused && !stop.signal.aborted && !expired()
        && (rotatePending || decision(goal) === "continue")) {
        rotatePending = false;
        const input = prompt(goal);
        const attempt: Attempt = { session: session.id, request: randomUUID() };
        goal.attempts.push(attempt);
        goal.phase = "running";
        save(goal); // Charge before send, even if we never learn the run ID.
        if (expired()) throw new ControlError("limit");
        const result = await session.run(attempt.request, input, event => {
          if (event.type === "run-started") {
            attempt.run = event.run;
            save(goal);
          }
        });
        attempt.outcome = result.outcome;
        attempt.tokens = result.tokens;
        attempt.selection = selection(goal.spec, result.text);
        const next = decision(goal);
        if (expired() || stop.signal.aborted) break;
        goal.phase = next === "verified" ? "completed" : next === "continue" ? "paused" : "blocked";
        save(goal);
        if (goal.phase !== "paused") return;
      }
      if (expired() || stop.signal.aborted) {
        goal.phase = stop.signal.reason === "cancelled" ? "cancelled" : "interrupted";
        save(goal);
      }
    });
  } catch (error) {
    // A failed checkpoint must stop dispatch. Never overwrite an uncertain
    // publication with a guessed result. The prior intent remains reviewable.
    if (!(error instanceof ControlError)) throw error;
    goal.phase = stop.signal.reason === "cancelled" ? "cancelled" : "interrupted";
    save(goal);
    if (goal.phase !== "cancelled") throw error;
  } finally {
    clearTimeout(timer);
    terminal?.close();
    process.off("SIGINT", pause);
    process.off("SIGTERM", cancel);
  }
  show(goal);
  if (goal.phase !== "completed") process.exitCode = 2;
}

async function main([path, name, action, ...args]: string[]) {
  requireInput(path && name === command);
  const dir = privateDirectory(path);
  if (action === "status" && !args.length) return show(load(dir));
  await exclusive(dir, async save => {
    if (action === "create" && args.length === 1) {
      requireInput(!lstatSync(join(dir, "goal.json"), { throwIfNoEntry: false }));
      const spec = parseSpec(readJson(args[0], 16384));
      const goal: Goal = { version: 1, id: randomUUID(), spec, attempts: [], phase: "paused",
        deadline: Date.now() + spec.seconds * 1000 };
      save(goal);
      return show(goal);
    }
    const goal = load(dir);
    if (action === "cancel" && !args.length && goal.phase !== "completed") {
      goal.phase = "cancelled";
      save(goal);
      return show(goal);
    }
    let rotate = false;
    if (action === "recover") {
      requireInput(goal.phase === "running" || goal.phase === "interrupted");
      requireInput(args.shift() === "--reviewed" &&
        args.shift() === (goal.attempts.at(-1)?.request ?? goal.id));
    } else if (action === "rotate") {
      requireInput(goal.phase === "blocked" && decision(goal) === "limit-reached"
        && goal.attempts.length < goal.spec.maxRuns);
      requireInput(args.shift() === "--reviewed" &&
        args.shift() === (goal.attempts.at(-1)?.request ?? goal.id));
      rotate = true;
    } else {
      requireInput(action === "resume" && goal.phase === "paused");
    }
    const [grant, binary, config, model] = args;
    requireInput(args.length === 4 && grant === "--allow-run" && isAbsolute(binary)
      && isAbsolute(config) && model && (rotate || decision(goal) === "continue"));
    const root = mkdtempSync(join(dir, "workspace-"));
    try {
      await activate(goal, { binary, config, model, root }, save, rotate);
    } finally {
      rmdirSync(root);
    }
  });
}

main(process.argv.slice(2)).catch(error => {
  const code = error instanceof ControlError ? error.code : "command, state or storage error";
  console.error(`Goal stopped: ${code}. Check /goal status and extensions/typescript/README.md.`);
  process.exitCode = 1;
});
