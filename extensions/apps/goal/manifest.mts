// Static reviewed-extension registration for the optional trusted host.
// Loading code is deliberately outside this module; the host pins the artifact
// before calling register and keeps handlers in memory only.
const RIGHT_NAMES = ["observe.lifecycle", "observe.usage", "run.submit", "run.cancel", "state.own"] as const;
export const RIGHTS = Object.freeze(RIGHT_NAMES);
const ALLOWED_RIGHTS = new Set<string>(RIGHT_NAMES);

export type Manifest = {
  manifest: 1; id: string; version: string; protocol: {min: number; max: number};
  requests: string[]; commands: {id: string; title: string; requires: string[]}[];
};
type Artifact = { digest: string; manifest: Manifest; handler: (args: Record<string, string>) => string };
type Entry = { digest: string; manifest: Manifest; handler: Artifact["handler"]; generation: number };
type RecordValue = Record<string, unknown>;

function check(value: unknown): asserts value {
  if (!value) throw new Error("invalid-manifest");
}
function object(value: unknown, allowed: readonly string[]): RecordValue {
  check(value !== null && typeof value === "object" && !Array.isArray(value));
  const record = value as RecordValue;
  check(Object.keys(record).every(key => allowed.includes(key)));
  return record;
}
function own(record: RecordValue, key: string): unknown {
  check(Object.hasOwn(record, key));
  return record[key];
}
function dense(value: unknown, min: number, max: number): unknown[] {
  check(Array.isArray(value) && value.length >= min && value.length <= max);
  const array = value as unknown[];
  for (let index = 0; index < array.length; index++) check(Object.hasOwn(array, index));
  return array;
}
function id(value: unknown): string {
  check(typeof value === "string"
    && /^[a-z0-9_-]{1,64}(?:\.[a-z0-9_-]{1,64})*$/.test(value)
    && value.length <= 96);
  return value;
}
function semver(value: unknown): string {
  check(typeof value === "string" && value.length <= 32
    && /^[0-9]+\.[0-9]+\.[0-9]+$/.test(value));
  return value;
}

export function parseManifest(value: unknown): Manifest {
  const root = object(value, ["manifest", "id", "version", "protocol", "requests", "commands"]);
  const manifestVersion = own(root, "manifest");
  const manifestId = id(own(root, "id"));
  const version = semver(own(root, "version"));
  const protocolValue = own(root, "protocol");
  const requestsValue = own(root, "requests");
  const commandsValue = own(root, "commands");

  check(manifestVersion === 1);
  const protocol = object(protocolValue, ["min", "max"]);
  const min = own(protocol, "min");
  const max = own(protocol, "max");
  check(Number.isSafeInteger(min) && Number.isSafeInteger(max) && min === 1 && max === 1);

  const requests: string[] = [];
  const seenRights = new Set<string>();
  for (const right of dense(requestsValue, 0, RIGHT_NAMES.length)) {
    check(typeof right === "string" && ALLOWED_RIGHTS.has(right) && !seenRights.has(right));
    seenRights.add(right);
    requests.push(right);
  }

  const prefix = manifestId.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const commandPattern = new RegExp(`^${prefix}:[a-z0-9_-]{1,32}$`);
  const commands: Manifest["commands"] = [];
  const seenCommands = new Set<string>();
  for (const commandValue of dense(commandsValue, 1, 16)) {
    const command = object(commandValue, ["id", "title", "requires"]);
    const commandIdValue = own(command, "id");
    const titleValue = own(command, "title");
    const requiresValue = own(command, "requires");
    check(typeof commandIdValue === "string"
      && commandPattern.test(commandIdValue) && !seenCommands.has(commandIdValue));
    check(typeof titleValue === "string" && titleValue.trim().length > 0 && titleValue.length <= 80);
    const commandId = commandIdValue as string;
    const title = titleValue as string;
    const requires: string[] = [];
    const seenRequires = new Set<string>();
    for (const right of dense(requiresValue, 0, requests.length)) {
      check(typeof right === "string" && requests.includes(right) && !seenRequires.has(right));
      seenRequires.add(right);
      requires.push(right);
    }
    seenCommands.add(commandId);
    commands.push({id: commandId, title, requires});
  }

  const snapshot: Manifest = {
    manifest: 1,
    id: manifestId,
    version,
    protocol: {min: 1, max: 1},
    requests,
    commands,
  };
  check(new TextEncoder().encode(JSON.stringify(snapshot)).length <= 16384);
  return snapshot;
}

export class CommandRegistry {
  #entries = new Map<string, Entry>();
  #generation = 0;
  register(artifact: Artifact, pinnedDigest: string) {
    const input = object(artifact, ["digest", "manifest", "handler"]);
    const digestValue = own(input, "digest");
    const manifest = parseManifest(own(input, "manifest"));
    const handlerValue = own(input, "handler");
    check(typeof digestValue === "string" && /^[a-f0-9]{64}$/.test(digestValue)
      && digestValue === pinnedDigest && typeof handlerValue === "function");
    const digest = digestValue;
    const handler = handlerValue as Artifact["handler"];
    const generation = ++this.#generation;
    for (const command of manifest.commands) check(!this.#entries.has(command.id));
    const entry: Entry = { digest, manifest, handler, generation };
    for (const command of manifest.commands) this.#entries.set(command.id, entry);
    let active = true;
    return {
      generation,
      unregister: () => {
        if (!active) return;
        active = false;
        for (const [id, stored] of this.#entries) {
          if (stored.generation === generation) this.#entries.delete(id);
        }
      },
      invoke: (commandId: string, args: Record<string, string> = {}) => {
        check(active);
        const stored = this.#entries.get(commandId);
        check(stored && stored.generation === generation);
        return stored.handler(Object.freeze({...args}));
      },
    };
  }
}
