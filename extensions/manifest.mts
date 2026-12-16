// Static reviewed-extension registration for the optional trusted host.
// Loading code is deliberately outside this module; the host pins the artifact
// before calling register and keeps handlers in memory only.
export const RIGHTS = new Set(["observe.lifecycle", "observe.usage", "run.submit", "run.cancel", "state.own"]);
export type Manifest = {
  manifest: 1; id: string; version: string; protocol: {min: number; max: number};
  requests: string[]; commands: {id: string; title: string; requires: string[]}[];
};
type Artifact = { digest: string; manifest: Manifest; handler: (args: Record<string, string>) => string };
type Entry = Artifact & { generation: number };

function check(value: unknown): asserts value {
  if (!value) throw new Error("invalid-manifest");
}
function keys(value: unknown, allowed: string[]): asserts value is Record<string, unknown> {
  check(value && typeof value === "object" && !Array.isArray(value));
  check(Object.keys(value).every(key => allowed.includes(key)));
}
function id(value: unknown) {
  return typeof value === "string" && /^[a-z0-9_-]{1,64}(?:\.[a-z0-9_-]{1,64})*$/.test(value)
    && (value as string).length <= 96;
}
export function parseManifest(value: unknown): Manifest {
  keys(value, ["manifest", "id", "version", "protocol", "requests", "commands"]);
  check(value.manifest === 1 && id(value.id) && typeof value.version === "string"
    && /^[0-9]+\.[0-9]+\.[0-9]+$/.test(value.version));
  keys(value.protocol, ["min", "max"]);
  check(Number.isSafeInteger(value.protocol.min) && Number.isSafeInteger(value.protocol.max)
    && value.protocol.min === 1 && value.protocol.max === 1);
  check(Array.isArray(value.requests) && new Set(value.requests).size === value.requests.length
    && value.requests.every(right => typeof right === "string" && RIGHTS.has(right as string)));
  const requests = value.requests as string[];
  check(Array.isArray(value.commands) && value.commands.length >= 1 && value.commands.length <= 16);
  const prefix = (value.id as string).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  for (const command of value.commands) {
    keys(command, ["id", "title", "requires"]);
    check(typeof command.id === "string" && new RegExp(`^${prefix}:[a-z0-9_-]{1,32}$`).test(command.id));
    check(typeof command.title === "string" && command.title.trim().length > 0 && command.title.length <= 80);
    check(Array.isArray(command.requires) && command.requires.every(right =>
      typeof right === "string" && requests.includes(right)));
  }
  check(new Set(value.commands.map(command => command.id)).size === value.commands.length);
  check(new TextEncoder().encode(JSON.stringify(value)).length <= 16384);
  return value as Manifest;
}

export class CommandRegistry {
  #entries = new Map<string, Entry>();
  #generation = 0;
  register(artifact: Artifact, pinnedDigest: string) {
    const manifest = parseManifest(artifact.manifest);
    check(typeof artifact.digest === "string" && /^[a-f0-9]{64}$/.test(artifact.digest)
      && artifact.digest === pinnedDigest && typeof artifact.handler === "function");
    const generation = ++this.#generation;
    for (const command of manifest.commands) check(!this.#entries.has(command.id));
    for (const command of manifest.commands) this.#entries.set(command.id, {...artifact, manifest, generation});
    let active = true;
    return {
      generation,
      unregister: () => {
        if (!active) return;
        active = false;
        for (const [id, entry] of this.#entries) {
          if (entry.generation === generation) this.#entries.delete(id);
        }
      },
      invoke: (commandId: string, args: Record<string, string> = {}) => {
        check(active);
        const entry = this.#entries.get(commandId);
        check(entry && entry.generation === generation);
        return entry.handler(Object.freeze({...args}));
      },
    };
  }
}
