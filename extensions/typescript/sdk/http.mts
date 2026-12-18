// Browser-compatible adapter: fetch, AbortSignal and WHATWG streams only.
// No node:* imports and no access to the operator bearer credential.
import type {Discovery, CreateRequest, CreateResponse, SubmitRequest, SubmitResponse,
  Snapshot, ProjectedEvent, QueueResponse, SteerResponse, RestoreResponse} from "./protocol.generated.mts";
import {SchemaError, validateCancelResponse, validateCreateRequest, validateCreateResponse,
  validateDiscovery, validateProjectedEvent, validateQueueRequest, validateQueueResponse,
  validateRestoreRequest, validateRestoreResponse, validateSnapshot, validateSteerRequest,
  validateSteerResponse, validateSubmitRequest, validateSubmitResponse} from "./validate.mts";

export class HttpControlError extends Error {
  readonly code: "invalid" | "unauthorized" | "forbidden" | "conflict" | "limit" | "unsupported" | "protocol" | "interrupted";
  readonly status?: number;
  constructor(code: HttpControlError["code"], status?: number) {
    super(code);
    this.code = code;
    this.status = status;
  }
}

export type Options = {
  baseUrl: string; grant: string; installation: string;
  capabilities?: Discovery; fetch?: typeof fetch; maxFrameBytes?: number;
};
type Headers = Record<string, string>;

function mapStatus(status: number): HttpControlError {
  if (status === 401) return new HttpControlError("unauthorized", status);
  if (status === 403) return new HttpControlError("forbidden", status);
  if (status === 400) return new HttpControlError("invalid", status);
  if (status === 404) return new HttpControlError("unsupported", status);
  if (status === 409) return new HttpControlError("conflict", status);
  if (status === 429) return new HttpControlError("limit", status);
  return new HttpControlError("protocol", status);
}

export class HttpClient {
  readonly baseUrl: string;
  readonly grant: string;
  readonly installation: string;
  readonly fetchImpl: typeof fetch;
  private knownCapabilities?: Discovery;
  private readonly maxEventBytes: number;
  private readonly maxResponseBytes: number;
  constructor(options: Options) {
    const baseUrl = options.baseUrl.endsWith("/") ? options.baseUrl : options.baseUrl + "/";
    if (!/^http:\/\/(127\.0\.0\.1|localhost)(:\d+)?\//.test(baseUrl)
      || !/^[a-f0-9]{64}$/.test(options.grant)
      || !/^[a-fA-F0-9]{64}$/.test(options.installation)
      || (options.maxFrameBytes !== undefined
        && (!Number.isSafeInteger(options.maxFrameBytes)
          || options.maxFrameBytes < 1 || options.maxFrameBytes > 1048576))) {
      throw new HttpControlError("invalid");
    }
    this.baseUrl = baseUrl;
    this.grant = options.grant;
    this.installation = options.installation;
    this.maxEventBytes = options.maxFrameBytes ?? 131072;
    this.maxResponseBytes = options.maxFrameBytes ?? 1048576;
    this.knownCapabilities = options.capabilities ? validateDiscovery(options.capabilities) : undefined;
    this.fetchImpl = options.fetch ?? globalThis.fetch;
  }
  get capabilities(): Discovery | undefined {
    return this.knownCapabilities;
  }
  private requireFeature(feature: Discovery["features"][number]) {
    const capabilities = this.knownCapabilities;
    if (!capabilities || !capabilities.features.includes(feature)) {
      throw new HttpControlError("unsupported");
    }
  }
  private headers(operation?: string): Headers {
    const headers: Headers = {
      "x-nxa-grant": this.grant,
      "x-nxa-installation": this.installation,
      "content-type": "application/json",
    };
    if (operation) headers["x-nxa-operation"] = operation;
    return headers;
  }
  private async call(path: string, init: RequestInit): Promise<unknown> {
    let response: Response;
    try {
      response = await this.fetchImpl(new URL(path, this.baseUrl), init);
    } catch (error) {
      if (init.signal?.aborted) throw new HttpControlError("interrupted");
      throw new HttpControlError("protocol");
    }
    if (!response.ok) throw mapStatus(response.status);
    try {
      return await this.readJson(response, init.signal);
    } catch (error) {
      if (error instanceof HttpControlError) throw error;
      if (init.signal?.aborted) throw new HttpControlError("interrupted");
      throw new HttpControlError("protocol", response.status);
    }
  }
  private async readJson(response: Response, signal?: AbortSignal | null): Promise<unknown> {
    if (!response.body) throw new HttpControlError("protocol", response.status);
    const reader = response.body.getReader();
    const chunks: Uint8Array[] = [];
    let total = 0;
    try {
      while (true) {
        if (signal?.aborted) {
          await reader.cancel().catch(() => {});
          throw new HttpControlError("interrupted");
        }
        const {done, value} = await reader.read();
        if (done) break;
        total += value.byteLength;
        if (total > this.maxResponseBytes) {
          await reader.cancel().catch(() => {});
          throw new HttpControlError("limit", response.status);
        }
        chunks.push(value);
      }
    } finally {
      try { reader.releaseLock(); } catch {}
    }
    try {
      const bytes = new Uint8Array(total);
      let offset = 0;
      for (const chunk of chunks) {
        bytes.set(chunk, offset);
        offset += chunk.byteLength;
      }
      return JSON.parse(new TextDecoder("utf-8", {fatal: true}).decode(bytes));
    } catch {
      throw new HttpControlError("protocol", response.status);
    }
  }
  async discover(signal?: AbortSignal): Promise<Discovery> {
    const value = await this.call("extensions/v1/capabilities", {
      method: "GET", headers: this.headers(), signal,
      credentials: "omit", redirect: "error",
    });
    let discovery: Discovery;
    try { discovery = validateDiscovery(value); } catch (error) {
      if (error instanceof SchemaError) throw new HttpControlError("protocol");
      throw error;
    }
    this.knownCapabilities = discovery;
    return discovery;
  }
  async createSession(request: CreateRequest, operationId: string, signal?: AbortSignal): Promise<CreateResponse> {
    this.requireFeature("session.create");
    try { validateCreateRequest(request); } catch { throw new HttpControlError("invalid"); }
    const value = await this.call("extensions/v1/sessions", {
      method: "POST", headers: this.headers(operationId), signal, credentials: "omit",
      redirect: "error", body: JSON.stringify(request),
    });
    try { return validateCreateResponse(value); } catch { throw new HttpControlError("protocol"); }
  }
  async submit(session: string, request: SubmitRequest, operationId: string, signal?: AbortSignal): Promise<SubmitResponse> {
    this.requireFeature("run.submit");
    try { validateSubmitRequest(request); } catch { throw new HttpControlError("invalid"); }
    const value = await this.call(`extensions/v1/sessions/${encodeURIComponent(session)}/runs`, {
      method: "POST", headers: this.headers(operationId), signal, credentials: "omit",
      redirect: "error", body: JSON.stringify(request),
    });
    try { return validateSubmitResponse(value); } catch { throw new HttpControlError("protocol"); }
  }
  async snapshot(session: string, run: string, signal?: AbortSignal): Promise<Snapshot> {
    this.requireFeature("run.snapshot");
    const value = await this.call(
      `extensions/v1/sessions/${encodeURIComponent(session)}/snapshot?run=${encodeURIComponent(run)}`,
      {method: "GET", headers: this.headers(), signal, credentials: "omit", redirect: "error"},
    );
    if (!value || typeof value !== "object" || Array.isArray(value)) throw new HttpControlError("protocol");
    const object = value as Record<string, unknown>;
    if (Object.hasOwn(object, "session") && object.session !== session) {
      throw new HttpControlError("protocol");
    }
    const candidate = {...object, session};
    let snapshot: Snapshot;
    try { snapshot = validateSnapshot(candidate); } catch { throw new HttpControlError("protocol"); }
    if (snapshot.run !== run) throw new HttpControlError("protocol");
    return snapshot;
  }
  async cancel(session: string, run: string, operationId: string, signal?: AbortSignal): Promise<void> {
    this.requireFeature("run.cancel");
    const value = await this.call(
      `extensions/v1/sessions/${encodeURIComponent(session)}/runs/${encodeURIComponent(run)}/cancel`,
      {method: "POST", headers: this.headers(operationId), signal, credentials: "omit",
        redirect: "error", body: "{}"},
    );
    try { validateCancelResponse(value); } catch { throw new HttpControlError("protocol"); }
  }
  async queue(
    session: string, request: SubmitRequest, submissionId: string, operationId: string, signal?: AbortSignal,
  ): Promise<QueueResponse> {
    this.requireFeature("queue.add");
    let body: unknown;
    try {
      validateSubmitRequest(request);
      body = validateQueueRequest({...request, delivery: "queue", submission_id: submissionId});
    } catch { throw new HttpControlError("invalid"); }
    const value = await this.call(`extensions/v1/sessions/${encodeURIComponent(session)}/runs`, {
      method: "POST", headers: this.headers(operationId), signal, credentials: "omit",
      redirect: "error", body: JSON.stringify(body),
    });
    try { return validateQueueResponse(value); } catch { throw new HttpControlError("protocol"); }
  }
  async steer(
    session: string, run: string, request: SubmitRequest, submissionId: string,
    operationId: string, signal?: AbortSignal,
  ): Promise<SteerResponse> {
    this.requireFeature("run.steer");
    let body: unknown;
    try {
      validateSubmitRequest(request);
      body = validateSteerRequest({...request, delivery: "steer", submission_id: submissionId, run});
    } catch { throw new HttpControlError("invalid"); }
    const value = await this.call(`extensions/v1/sessions/${encodeURIComponent(session)}/runs`, {
      method: "POST", headers: this.headers(operationId), signal, credentials: "omit",
      redirect: "error", body: JSON.stringify(body),
    });
    try { return validateSteerResponse(value); } catch { throw new HttpControlError("protocol"); }
  }
  async restore(
    session: string, request: CreateRequest, operationId: string, signal?: AbortSignal,
  ): Promise<RestoreResponse> {
    this.requireFeature("session.restore");
    let body: unknown;
    try { body = validateRestoreRequest(request); } catch { throw new HttpControlError("invalid"); }
    const value = await this.call(`extensions/v1/sessions/${encodeURIComponent(session)}/restore`, {
      method: "POST", headers: this.headers(operationId), signal, credentials: "omit",
      redirect: "error", body: JSON.stringify(body),
    });
    try { return validateRestoreResponse(value); } catch { throw new HttpControlError("protocol"); }
  }
  async observe(
    session: string,
    run: string,
    onEvent?: (event: ProjectedEvent) => void,
    signal?: AbortSignal,
  ): Promise<ProjectedEvent> {
    this.requireFeature("run.observe");
    let response: Response;
    try {
      response = await this.fetchImpl(
        new URL(`extensions/v1/sessions/${encodeURIComponent(session)}/runs/${encodeURIComponent(run)}/events`, this.baseUrl),
        {method: "GET", headers: this.headers(), signal, credentials: "omit", redirect: "error"},
      );
    } catch {
      if (signal?.aborted) throw new HttpControlError("interrupted");
      throw new HttpControlError("protocol");
    }
    if (!response.ok) throw mapStatus(response.status);
    if (!response.body) throw new HttpControlError("protocol");
    const capabilities = this.knownCapabilities;
    if (!capabilities) throw new HttpControlError("unsupported");
    const expectedEpoch = capabilities.epoch;
    let expectedCursor = 0;
    let previousSource: number | undefined;
    let terminal: ProjectedEvent | undefined;
    try {
      for await (const value of sse(response.body, this.maxEventBytes, signal)) {
        if (signal?.aborted) throw new HttpControlError("interrupted");
        let event: ProjectedEvent;
        try { event = validateProjectedEvent(value); } catch { throw new HttpControlError("protocol"); }
        if (event.epoch !== expectedEpoch || event.session !== session || event.run !== run
          || event.cursor !== expectedCursor
          || (previousSource === undefined
            ? event.source_sequence !== 0 || event.kind !== "run.started"
            : event.source_sequence <= previousSource || event.kind === "run.started")) {
          throw new HttpControlError("protocol");
        }
        if (event.terminal !== (event.kind === "run.finished")) {
          throw new HttpControlError("protocol");
        }
        previousSource = event.source_sequence;
        expectedCursor++;
        // Callbacks receive an isolated copy; mutating it must not change
        // lifecycle checks or the returned terminal event.
        const delivered = JSON.parse(JSON.stringify(event)) as ProjectedEvent;
        onEvent?.(delivered);
        if (event.terminal) {
          terminal = event;
          break;
        }
      }
    } catch (error) {
      if (error instanceof HttpControlError) throw error;
      if (signal?.aborted) throw new HttpControlError("interrupted");
      throw new HttpControlError("interrupted");
    }
    if (signal?.aborted) throw new HttpControlError("interrupted");
    if (!terminal) throw new HttpControlError("protocol");
    return terminal;
  }
}

const SSE_DELIMITER_PREFIXES = ["\n", "\n\r", "\r", "\r\n", "\r\n\r"];

// A trailing prefix of the next blank-line delimiter belongs to framing, not
// to the current event block. Excluding it keeps the byte limit independent
// of network chunk boundaries; complete blocks are still checked exactly.
function pendingDelimiterBytes(buffer: string): number {
  for (let length = Math.min(3, buffer.length); length > 0; length--) {
    if (SSE_DELIMITER_PREFIXES.includes(buffer.slice(-length))) return length;
  }
  return 0;
}

// Shared browser/Node SSE parser. Bounds one event and rejects malformed JSON.
export async function* sse(
  body: AsyncIterable<Uint8Array>, maxEventBytes = 131072, signal?: AbortSignal,
): AsyncGenerator<unknown> {
  const decoder = new TextDecoder("utf-8", {fatal: true});
  const encoder = new TextEncoder();
  let buffer = "";
  const limit = Math.min(maxEventBytes, 1048576);
  const source = body[Symbol.asyncIterator]();
  let completed = false;
  async function nextChunk() {
    if (!signal) return source.next();
    if (signal.aborted) throw new HttpControlError("interrupted");
    let onAbort: (() => void) | undefined;
    const aborted = new Promise<never>((_, reject) => {
      onAbort = () => reject(new HttpControlError("interrupted"));
      signal.addEventListener("abort", onAbort, {once: true});
    });
    try {
      return await Promise.race([source.next(), aborted]);
    } finally {
      if (onAbort) signal.removeEventListener("abort", onAbort);
    }
  }
  try {
    while (true) {
      const step = await nextChunk();
      if (step.done) {
        completed = true;
        break;
      }
      if (signal?.aborted) throw new HttpControlError("interrupted");
      let text: string;
      try { text = decoder.decode(step.value, {stream: true}); } catch { throw new HttpControlError("protocol"); }
      buffer += text;
      let match = buffer.match(/\r?\n\r?\n/);
      while (match?.index !== undefined) {
        const block = buffer.slice(0, match.index);
        buffer = buffer.slice(match.index + match[0].length);
        if (encoder.encode(block).length > limit) throw new HttpControlError("limit");
        const data = block.split(/\r?\n/).filter(line => line.startsWith("data:"))
          .map(line => line.slice(5).trimStart()).join("\n");
        if (data) {
          try { yield JSON.parse(data); } catch { throw new HttpControlError("protocol"); }
        }
        match = buffer.match(/\r?\n\r?\n/);
      }
      if (encoder.encode(buffer).length - pendingDelimiterBytes(buffer) > limit) {
        throw new HttpControlError("limit");
      }
    }
    if (signal?.aborted) throw new HttpControlError("interrupted");
    try { decoder.decode(); } catch { throw new HttpControlError("protocol"); }
    if (buffer.trim()) throw new HttpControlError("protocol");
  } finally {
    if (!completed) {
      try { await source.return?.(); } catch {}
    }
  }
}
