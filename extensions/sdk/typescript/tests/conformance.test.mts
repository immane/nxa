import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { SchemaError, validateDefinition, validateDiscovery, validateSchema, validateSnapshot } from "../validate.mts";

const schema = JSON.parse(readFileSync(new URL("../../../protocol/v1.schema.json", import.meta.url), "utf8"));
const conformance = JSON.parse(readFileSync(new URL("../../../protocol/fixtures/v1-conformance.json", import.meta.url), "utf8"));

type FixtureCase = { name: string; definition: string; value: unknown };
type WireFixtureCase = FixtureCase & { fixture: string };

test("revisioned conformance fixtures cover accepted, legacy, additive and rejected shapes", () => {
  assert.equal(schema.$id, "https://nxa.local/protocol/extensions/v1");
  assert.equal(schema.version, 1);
  assert.equal(conformance.version, 1);
  assert.ok(conformance.cases.length >= 10);
  assert.ok(conformance.rejected.length >= 8);
  for (const entry of conformance.cases as FixtureCase[]) {
    assert.doesNotThrow(() => validateDefinition(entry.definition, entry.value), entry.name);
  }
  for (const entry of conformance.rejected as FixtureCase[]) {
    assert.throws(() => validateDefinition(entry.definition, entry.value), SchemaError, entry.name);
  }
});

test("conformance fixtures pin the golden frames emitted by the Rust wire encoder", () => {
  assert.ok(conformance.wireFixtures.length >= 15);
  for (const entry of conformance.wireFixtures as WireFixtureCase[]) {
    const value = JSON.parse(readFileSync(
      new URL(`../../../../crates/nxa-wire/tests/fixtures/${entry.fixture}.json`, import.meta.url), "utf8"));
    assert.doesNotThrow(() => validateDefinition(entry.definition, value), entry.name);
  }
});

test("malformed raw input fails before schema validation and semantic checks fail closed", () => {
  for (const entry of conformance.rawMalformed as {name: string; text: string}[]) {
    if (entry.name === "truncated-json") {
      assert.throws(() => JSON.parse(entry.text), SyntaxError);
      continue;
    }
    assert.throws(() => validateDefinition("GrantError", JSON.parse(entry.text)), SchemaError);
  }
  const discovery = (conformance.cases as FixtureCase[]).find(entry => entry.name === "discovery")!.value;
  assert.throws(() => validateDiscovery({...discovery as object, protocol: {min: 2, max: 2}}), SchemaError);
  assert.throws(() => validateDiscovery({...discovery as object, protocol: {min: 0, max: 0}}), SchemaError);
  assert.doesNotThrow(() => validateDiscovery({...discovery as object, protocol: {min: 0, max: 1}}));
  assert.doesNotThrow(() => validateDiscovery({...discovery as object, protocol: {min: 1, max: 2}}));
  const snapshot = (conformance.cases as FixtureCase[]).find(entry => entry.name === "snapshot-active")!.value;
  assert.throws(() => validateSnapshot({...snapshot as object, outcome: "completed"}), SchemaError);
  assert.throws(() => validateSnapshot({...snapshot as object, lifecycle: "finalized"}), SchemaError);
  const finalized = (conformance.cases as FixtureCase[]).find(entry => entry.name === "snapshot-finalized")!.value;
  assert.throws(() => validateSnapshot({...finalized as object, last_sequence: null}), SchemaError);
  const nullableArray = {type: ["array", "null"], items: {type: "string"}};
  assert.doesNotThrow(() => validateSchema(nullableArray as never, null));
  assert.throws(() => validateSchema(nullableArray as never, ["ok", 7]), SchemaError);
});
