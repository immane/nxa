import {
  closeSync, constants, fstatSync, fsyncSync, lstatSync, openSync, readSync,
  realpathSync, renameSync, unlinkSync, writeFileSync,
} from "node:fs";
import { randomUUID } from "node:crypto";
import { isAbsolute, join } from "node:path";
import { parseGoal } from "./goal.mts";
import type { Goal } from "./goal.mts";

const LIMIT = 128 * 1024;

// POSIX pilot. The operator supplies a private directory in a trusted parent
// outside all projects. No path is derived from model output or an objective.
export function privateDirectory(path: string) {
  if (!isAbsolute(path) || !process.getuid) throw new Error("private-directory-required");
  const stat = lstatSync(path);
  if (!stat.isDirectory() || stat.uid !== process.getuid() || (stat.mode & 0o077))
    throw new Error("private-directory-required");
  return realpathSync(path);
}

export function readJson(path: string, limit: number): unknown {
  const fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile() || stat.size > limit) throw new Error("invalid-document");
    const buffer = Buffer.alloc(limit + 1);
    let size = 0;
    while (size <= limit) {
      const count = readSync(fd, buffer, size, buffer.length - size, null);
      if (!count) break;
      size += count;
    }
    if (size !== stat.size) throw new Error("invalid-document");
    return JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(buffer.subarray(0, size)));
  } finally {
    closeSync(fd);
  }
}

export function load(dir: string) {
  return parseGoal(readJson(join(dir, "goal.json"), LIMIT));
}

// Lock spans activation and all checkpoints. A crash leaves a visible lock;
// neither age nor a reused PID proves that an earlier writer is gone.
export async function exclusive(dir: string, work: (save: (goal: Goal) => void) => Promise<void>) {
  const lock = join(dir, "writer.lock");
  const owner = openSync(lock, "wx", 0o600);
  try {
    writeFileSync(owner, String(process.pid));
    await work(goal => {
      const contents = JSON.stringify(goal);
      if (Buffer.byteLength(contents) > LIMIT) throw new Error("state-limit");
      const tmp = join(dir, `checkpoint-${randomUUID()}`);
      const fd = openSync(tmp, "wx", 0o600);
      try {
        writeFileSync(fd, contents);
        fsyncSync(fd);
      } finally {
        closeSync(fd);
      }
      renameSync(tmp, join(dir, "goal.json"));
      const parent = openSync(dir, "r");
      try { fsyncSync(parent); } finally { closeSync(parent); }
    });
  } finally {
    closeSync(owner);
    unlinkSync(lock);
  }
}
