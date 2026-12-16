import assert from "node:assert/strict";
import {test} from "node:test";
import {CommandRegistry, parseManifest} from "./manifest.mts";

const manifest = {
  manifest: 1 as const, id: "example.planner", version: "1.0.0",
  protocol: {min: 1, max: 1}, requests: ["state.own", "run.submit"],
  commands: [{id: "example.planner:plan", title: "Plan", requires: ["run.submit"]}],
};
const digest = "a".repeat(64);

test("manifest names, rights and authority are closed", () => {
  parseManifest(manifest);
  assert.throws(() => parseManifest({...manifest, requests: ["run.*"]}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, approve: true}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, commands: [{...manifest.commands[0], requires: ["observe.usage"]}]}), /invalid-manifest/);
  assert.throws(() => parseManifest({...manifest, commands: [{...manifest.commands[0], id: "other:plan"}]}), /invalid-manifest/);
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
  registry.register({digest, manifest, handler: () => "new"}, digest);
});
