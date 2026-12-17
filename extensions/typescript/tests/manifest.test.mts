import assert from "node:assert/strict";
import {test} from "node:test";
import {CommandRegistry, parseManifest, RIGHTS} from "../manifest.mts";

const manifest = {
  manifest: 1 as const, id: "example.planner", version: "1.0.0",
  protocol: {min: 1, max: 1}, requests: ["state.own", "run.submit"],
  commands: [{id: "example.planner:plan", title: "Plan", requires: ["run.submit"]}],
};
const digest = "a".repeat(64);

test("manifest names, rights and authority are closed", () => {
  parseManifest(manifest);
  assert.throws(() => parseManifest({...manifest, requests: ["run.*"]}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, requests: ["run.submit", "run.submit"]}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, approve: true}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, commands: [{...manifest.commands[0], requires: ["observe.usage"]}]}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, commands: [{...manifest.commands[0], id: "other:plan"}]}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, commands: []}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, commands: [manifest.commands[0], manifest.commands[0]]}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, protocol: {min: 1, max: 2}}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, version: "1.0"}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, id: "Example.Planner"}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, commands: [{...manifest.commands[0], title: " "}]}), /invalid-manifest/);
  const many = Array.from({length: 17}, (_, i) => ({
    ...manifest.commands[0], id: `example.planner:cmd${i}`,
  }));
  assert.throws(() => parseManifest({...manifest, commands: many}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, version: `${"1".repeat(17000)}.0.0`}), /invalid-manifest/);
});

test("parseManifest detached snapshots reject sparse, prototype and adaptive input", () => {
  const input = {...manifest, protocol: {...manifest.protocol},
    requests: [...manifest.requests],
    commands: manifest.commands.map(command => ({...command, requires: [...command.requires]}))};
  const parsed = parseManifest(input);
  assert.notEqual(parsed, input);
  assert.notEqual(parsed.commands, input.commands);
  assert.notEqual(parsed.commands[0].requires, input.commands[0].requires);
  input.commands[0].id = "other:bad";
  input.requests.push("state.own");
  assert.equal(parsed.commands[0].id, "example.planner:plan");
  assert.deepEqual(parsed.requests, ["state.own", "run.submit"]);

  const inherited = Object.create({...manifest});
  assert.throws(() => parseManifest(inherited), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, requests: [, "run.submit"]}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest,
    commands: [{...manifest.commands[0], requires: [, "run.submit"]}]}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest,
    commands: [{...manifest.commands[0], requires: ["run.submit", "run.submit"]}]}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest,
    commands: [, manifest.commands[0]]}), /invalid-manifest/);

  let reads = 0;
  const adaptive = {
    manifest: 1 as const, id: "example.planner", version: "1.0.0",
    protocol: {min: 1, max: 1}, requests: [],
    get commands() {
      reads++;
      return reads <= 2
        ? [{id: "example.planner:plan", title: "Plan", requires: []}]
        : [{id: "outside:bad", title: "Bad", requires: []}];
    },
  };
  const registry = new CommandRegistry();
  let entry: ReturnType<CommandRegistry["register"]> | undefined;
  try {
    entry = registry.register({digest, manifest: adaptive as typeof manifest, handler: () => "bad"}, digest);
  } catch {
    entry = undefined;
  }
  if (entry) {
    assert.throws(() => entry.invoke("outside:bad"), /invalid-manifest/);
    assert.equal(entry.invoke("example.planner:plan"), "bad");
  }
});

test("exported rights are immutable and cannot widen the allowlist", () => {
  assert.equal(Object.isFrozen(RIGHTS), true);
  try { (RIGHTS as unknown as {add?: (value: string) => void}).add?.("run.elevate"); } catch {}
  assert.throws(() => parseManifest({...manifest, requests: ["run.elevate"],
    commands: [{...manifest.commands[0], requires: ["run.elevate"]}]}), /invalid-manifest/);
});

test("pinned reviewed code registers once, rejects collisions and stops after unload", () => {
  const registry = new CommandRegistry();
  const entry = registry.register({
    digest, manifest, handler: args => String(args.value ?? ""),
  }, digest);
  assert.equal(entry.invoke("example.planner:plan", {value: "ok"}), "ok");
  assert.throws(() => registry.register({digest, manifest,
    handler: () => "duplicate"}, digest), /invalid-manifest/);
  assert.throws(() => registry.register({digest: "b".repeat(64), manifest,
    handler: () => "other"}, digest), /invalid-manifest/);
  assert.throws(() => entry.invoke("other.command:plan"), /invalid-manifest/);
  entry.unregister();
  assert.throws(() => entry.invoke("example.planner:plan"), /invalid-manifest/);
  entry.unregister();
  const replacement = registry.register({digest, manifest, handler: () => "new"}, digest);
  assert.equal(replacement.invoke("example.planner:plan"), "new");
  assert.throws(() => entry.invoke("example.planner:plan"), /invalid-manifest/);
  assert.throws(() => replacement.invoke("example.planner:unknown"), /invalid-manifest/);
});
