// Small runtime validator for the closed schema subset emitted above.
import {definitions} from "./protocol.generated.mts";
import type {
  Discovery, CreateRequest, CreateResponse, SubmitRequest, SubmitResponse,
  CancelRequest, CancelResponse, QueueRequest, QueueResponse, SteerRequest,
  SteerResponse, RestoreRequest, RestoreResponse, GrantError, Snapshot,
  ProjectedEvent,
} from "./protocol.generated.mts";

export class SchemaError extends Error {
  readonly code = "invalid";
}

export function valid(condition: unknown): asserts condition {
  if (!condition) throw new SchemaError("invalid protocol value");
}

type Schema = {
  $ref?: string; type?: string | readonly string[]; enum?: readonly unknown[];
  oneOf?: readonly Schema[]; properties?: Readonly<Record<string, Schema>>;
  required?: readonly string[]; additionalProperties?: boolean; items?: Schema;
};

export function validateSchema(schema: Schema, value: unknown): void {
  if (schema.$ref) {
    const name = schema.$ref.replace("#/definitions/", "");
    const target = (definitions as unknown as Record<string, Schema>)[name];
    valid(target);
    validateSchema(target, value);
    if (name === "Snapshot" || name === "StdioSnapshot") validateSnapshotSemantics(value);
    return;
  }
  if (schema.enum) return valid(schema.enum.includes(value));
  if (schema.oneOf) {
    let matches = 0;
    for (const branch of schema.oneOf) {
      try {
        validateSchema(branch, value);
        matches++;
      } catch (error) {
        if (!(error instanceof SchemaError)) throw error;
      }
    }
    return valid(matches === 1);
  }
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
  if (types.includes("array") && Array.isArray(value) && schema.items) {
    for (const item of value) validateSchema(schema.items, item);
  }
  if (types.includes("object") && value !== null && typeof value === "object" && !Array.isArray(value)) {
    const object = value as Record<string, unknown>;
    for (const key of schema.required ?? []) valid(Object.hasOwn(object, key));
    for (const key of Object.keys(object)) {
      const child = schema.properties?.[key];
      valid(child || schema.additionalProperties !== false);
      if (child) validateSchema(child, object[key]);
    }
  }
}

export function validateDefinition(name: string, value: unknown): unknown {
  valid(/^[A-Z][A-Za-z0-9]*$/.test(name) && Object.hasOwn(definitions, name));
  validateSchema({$ref: `#/definitions/${name}`}, value);
  return value;
}

export function validateDiscovery(value: unknown): Discovery {
  validateSchema({$ref: "#/definitions/Discovery"}, value);
  const discovery = value as Discovery;
  valid(discovery.protocol.min <= 1 && discovery.protocol.max >= 1);
  return discovery;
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
function validateSnapshotSemantics(value: unknown): void {
  const snapshot = value as Snapshot;
  valid(snapshot.lifecycle === "active"
    ? snapshot.outcome === null
    : snapshot.outcome !== null && snapshot.last_sequence !== null);
}

export function validateSnapshot(value: unknown): Snapshot {
  validateSchema({$ref: "#/definitions/Snapshot"}, value);
  return value as Snapshot;
}
export function validateGrantError(value: unknown): GrantError {
  validateSchema({$ref: "#/definitions/GrantError"}, value);
  return value as GrantError;
}
export function validateCancelRequest(value: unknown): CancelRequest {
  validateSchema({$ref: "#/definitions/CancelRequest"}, value);
  return value as CancelRequest;
}
export function validateCancelResponse(value: unknown): CancelResponse {
  validateSchema({$ref: "#/definitions/CancelResponse"}, value);
  return value as CancelResponse;
}
export function validateProjectedEvent(value: unknown): ProjectedEvent {
  validateSchema({$ref: "#/definitions/ProjectedEvent"}, value);
  return value as ProjectedEvent;
}
export function validateQueueRequest(value: unknown): QueueRequest {
  validateSchema({$ref: "#/definitions/QueueRequest"}, value);
  return value as QueueRequest;
}
export function validateQueueResponse(value: unknown): QueueResponse {
  validateSchema({$ref: "#/definitions/QueueResponse"}, value);
  return value as QueueResponse;
}
export function validateSteerRequest(value: unknown): SteerRequest {
  validateSchema({$ref: "#/definitions/SteerRequest"}, value);
  return value as SteerRequest;
}
export function validateSteerResponse(value: unknown): SteerResponse {
  validateSchema({$ref: "#/definitions/SteerResponse"}, value);
  return value as SteerResponse;
}
export function validateRestoreRequest(value: unknown): RestoreRequest {
  validateSchema({$ref: "#/definitions/RestoreRequest"}, value);
  return value as RestoreRequest;
}
export function validateRestoreResponse(value: unknown): RestoreResponse {
  validateSchema({$ref: "#/definitions/RestoreResponse"}, value);
  return value as RestoreResponse;
}
