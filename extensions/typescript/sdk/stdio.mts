import { spawn } from "node:child_process";
import { isAbsolute } from "node:path";
import { accepted, check, collect, confirm, ControlError, identifier, object, ready } from "./protocol.mts";
import type { Frame, Session } from "./protocol.mts";

export type Launch = { binary: string; config: string; model: string; root: string };

// readline would accumulate arbitrarily many bytes before the first LF.
export async function* frames(source: AsyncIterable<Buffer>): AsyncGenerator<Frame> {
  const buffer = Buffer.allocUnsafe(1_048_576);
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let size = 0;
  for await (const chunk of source) {
    let start = 0;
    while (start < chunk.length) {
      const lf = chunk.indexOf(10, start);
      const end = lf < 0 ? chunk.length : lf;
      if (size + end - start >= buffer.length) throw new ControlError("limit");
      size += chunk.copy(buffer, size, start, end);
      if (lf < 0) break;
      let frame: Frame;
      try {
        frame = object(JSON.parse(decoder.decode(buffer.subarray(0, size))));
      } catch {
        throw new ControlError("protocol");
      }
      check(frame.v === 1);
      yield frame;
      size = 0;
      start = lf + 1;
    }
  }
  check(size === 0);
}

// The caller owns authorization and the activation deadline. The callback
// borrows one session, never the process, its config, or a general send method.
export async function withSession(
  launch: Launch, signal: AbortSignal, use: (session: Session) => Promise<void>,
) {
  const { binary, config, root, model } = launch;
  check([binary, config, root].every(isAbsolute) && model.length > 0);
  signal.throwIfAborted();
  const child = spawn(binary, [
    "headless", "--stdio", "--config", config, "--tools-root", root,
    "--strict-tools", "--network", "disabled",
  ], { stdio: ["pipe", "pipe", "ignore"] });
  const closed = new Promise<void>(resolve => child.once("close", () => resolve()));
  const input = frames(child.stdout);
  let active: string | undefined;
  let closing = false;
  let busy = false;
  let kill: NodeJS.Timeout;
  function stop() {
    if (closing) return;
    closing = true;
    // EOF also covers a submitted run whose identity is not known yet.
    const cancel = active ? { v: 1, kind: "request", id: "stop", op: "cancel",
      request: "stop", run: active } : null;
    child.stdin.end(cancel ? JSON.stringify(cancel) + "\n" : "");
    // An async iterator suspended at yield can retain unread output and keep
    // the child's close event pending even after exit. No more frames are used.
    child.stdout.destroy();
    kill = setTimeout(() => child.kill("SIGKILL"), 5000);
  }
  child.on("error", stop);
  child.stdin.on("error", stop);
  signal.addEventListener("abort", stop, { once: true });
  function send(fields: Frame) {
    if (closing || signal.aborted) throw new ControlError("interrupted");
    const line = JSON.stringify({ v: 1, ...fields }) + "\n";
    if (Buffer.byteLength(line) > 1_048_576) throw new ControlError("limit");
    child.stdin.write(line);
  }
  async function next() {
    const item = await input.next().catch(error => {
      if (error instanceof ControlError) throw error;
      throw new ControlError("interrupted");
    });
    if (closing || signal.aborted || item.done) throw new ControlError("interrupted");
    return item.value;
  }
  try {
    send({ kind: "hello", protocol: { min: 1, max: 1 }, client: "nxa-goal/1" });
    ready(await next(), root);
    send({ kind: "request", id: "create", op: "session.create", model });
    const created = accepted(await next(), "create", model);
    check(created.helpers === false);
    const id = identifier(created.session);
    await use({
      id,
      async run(request, input, observe) {
        check(!busy && identifier(request) && input.length > 0 && Buffer.byteLength(input) <= 65536);
        busy = true;
        try {
          send({ kind: "request", id: request, op: "submit", request, session: id,
            profile: "plan", read_only: true, input });
          const result = await collect(next, id, model, request, event => {
            if (event.type === "run-started") active = event.run;
            if (event.type === "run-finished") active = undefined;
            observe(event);
          });
          send({ kind: "request", id: "snapshot", op: "snapshot", request: "snapshot", run: result.run });
          confirm(await next(), id, result);
          return result;
        } catch (error) {
          stop();
          throw error;
        } finally {
          busy = false;
        }
      },
    });
  } finally {
    signal.removeEventListener("abort", stop);
    stop();
    await closed;
    clearTimeout(kill!);
  }
}
