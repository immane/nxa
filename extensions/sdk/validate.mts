// Small runtime validator for the closed schema subset emitted above.
import {definitions} from "./protocol.generated.mts";
import type {Discovery, CreateRequest, CreateResponse, SubmitRequest, SubmitResponse, Snapshot} from "./protocol.generated.mts";

export class SchemaError extends Error {
  readonly code = "invalid";
}

export function valid(condition: unknown): asserts condition {
  if (!condition) throw new SchemaError("invalid protocol value");
}

type Schema = {
  $ref?: string; type?: string | readonly string[]; enum?: readonly unknown[];
  properties?: Readonly<Record<string, Schema>>; required?: readonly string[];
  additionalProperties?: boolean; items?: Schema;
};

export function validateSchema(schema: Schema, value: unknown): void {
  if (schema.$ref) {
    const name = schema.$ref.replace("#/definitions/", "");
    const target = (definitions as unknown as Record<string, Schema>)[name];
    valid(target);
    return validateSchema(target, value);
  }
  if (schema.enum) return valid(schema.enum.includes(value));
  const types = typeof schema.type === "string" ? [schema.type] : schema.type ?? [];
  const matches = types.some(t =>
    t === "null" ? value === null
    : t === "boolean" ? typeof value === "boolean"
    : t === "string" ? typeof value === "string"
    : t === "integer" ? typeof value === "number" && Number.isSafeInteger(value)
    : t === "number" ? typeof value === "number" && Number.isFinite(value)
    : t === "array" ? Array.isArray(value)
    : t === "object" ? value !== null && typeof value === "object" && !Array.isArray(value)
    : false);
  valid(matches);
  if (schema.type === "array" && schema.items) {
    valid(Array.isArray(value));
    for (const item of value) validateSchema(schema.items, item);
  }
  if (schema.type === "object") {
    valid(value !== null && typeof value === "object" && !Array.isArray(value));
    const object = value as Record<string, unknown>;
    for (const key of schema.required ?? []) valid(Object.hasOwn(object, key));
    for (const key of Object.keys(object)) {
      const child = schema.properties?.[key];
      valid(child || schema.additionalProperties !== false);
      if (child) validateSchema(child, object[key]);
    }
  }
}

export function validateDiscovery(value: unknown): Discovery {
  validateSchema({$ref: "#/definitions/Discovery"}, value);
  return value as Discovery;
}
export function validateCreateRequest(value: unknown): CreateRequest {
  validateSchema({$ref: "#/definitions/CreateRequest"}, value);
  return value as CreateRequest;
}
export function validateCreateResponse(value: unknown): CreateResponse {
  validateSchema({$ref: "#/definitions/CreateResponse"}, value);
  return value as CreateResponse;
}
export function validateSubmitRequest(value: unknown): SubmitRequest {
  validateSchema({$ref: "#/definitions/SubmitRequest"}, value);
  return value as SubmitRequest;
}
export function validateSubmitResponse(value: unknown): SubmitResponse {
  validateSchema({$ref: "#/definitions/SubmitResponse"}, value);
  return value as SubmitResponse;
}
export function validateSnapshot(value: unknown): Snapshot {
  validateSchema({$ref: "#/definitions/Snapshot"}, value);
  return value as Snapshot;
}
