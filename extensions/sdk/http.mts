// Browser-compatible adapter: fetch, AbortSignal and WHATWG streams only.
// No node:* imports and no access to the operator bearer credential.
import type {Discovery, CreateRequest, CreateResponse, SubmitRequest, SubmitResponse, Snapshot} from "./protocol.generated.mts";
import {SchemaError, validateCreateRequest, validateCreateResponse, validateDiscovery,
  validateSnapshot, validateSubmitRequest, validateSubmitResponse} from "./validate.mts";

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
  fetch?: typeof fetch; maxFrameBytes?: number;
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
  constructor(options: Options) {
    if (!/^http:\/\/(127\.0\.0\.1|localhost)(:\d+)?\//.test(options.baseUrl)
      || !/^[a-f0-9]{64}$/.test(options.grant)
      || !/^[a-fA-F0-9]{64}$/.test(options.installation)) {
      throw new HttpControlError("invalid");
    }
    this.baseUrl = options.baseUrl.endsWith("/") ? options.baseUrl : options.baseUrl + "/";
    this.grant = options.grant;
    this.installation = options.installation;
    this.fetchImpl = options.fetch ?? globalThis.fetch;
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
      return await response.json();
    } catch {
      throw new HttpControlError("protocol", response.status);
    }
  }
  async discover(signal?: AbortSignal): Promise<Discovery> {
    const value = await this.call("extensions/v1/capabilities", {
      method: "GET", headers: this.headers(), signal,
      credentials: "omit", redirect: "error",
    });
    try { return validateDiscovery(value); } catch (error) {
      if (error instanceof SchemaError) throw new HttpControlError("protocol");
      throw error;
    }
  }
  async createSession(request: CreateRequest, operationId: string, signal?: AbortSignal): Promise<CreateResponse> {
    try { validateCreateRequest(request); } catch { throw new HttpControlError("invalid"); }
    const value = await this.call("extensions/v1/sessions", {
      method: "POST", headers: this.headers(operationId), signal, credentials: "omit",
      redirect: "error", body: JSON.stringify(request),
    });
    try { return validateCreateResponse(value); } catch { throw new HttpControlError("protocol"); }
  }
  async submit(session: string, request: SubmitRequest, operationId: string, signal?: AbortSignal): Promise<SubmitResponse> {
    try { validateSubmitRequest(request); } catch { throw new HttpControlError("invalid"); }
    const value = await this.call(`extensions/v1/sessions/${encodeURIComponent(session)}/runs`, {
      method: "POST", headers: this.headers(operationId), signal, credentials: "omit",
      redirect: "error", body: JSON.stringify(request),
    });
    try { return validateSubmitResponse(value); } catch { throw new HttpControlError("protocol"); }
  }
  async snapshot(session: string, run: string, signal?: AbortSignal): Promise<Snapshot> {
    const value = await this.call(
      `extensions/v1/sessions/${encodeURIComponent(session)}/snapshot?run=${encodeURIComponent(run)}`,
      {method: "GET", headers: this.headers(), signal, credentials: "omit", redirect: "error"},
    );
    if (!value || typeof value !== "object" || Array.isArray(value)) throw new HttpControlError("protocol");
    const candidate = {...(value as Record<string, unknown>), session};
    try { return validateSnapshot(candidate); } catch { throw new HttpControlError("protocol"); }
  }
  async cancel(session: string, run: string, operationId: string, signal?: AbortSignal): Promise<void> {
    await this.call(
      `extensions/v1/sessions/${encodeURIComponent(session)}/runs/${encodeURIComponent(run)}/cancel`,
      {method: "POST", headers: this.headers(operationId), signal, credentials: "omit",
        redirect: "error", body: "{}"},
    );
  }
}

// Shared browser/Node SSE parser. Bounds one event and rejects malformed JSON.
export async function* sse(
  body: AsyncIterable<Uint8Array>, maxEventBytes = 131072, signal?: AbortSignal,
): AsyncGenerator<unknown> {
  const decoder = new TextDecoder("utf-8", {fatal: true});
  let buffer = "";
  let bytes = 0;
  const limit = Math.min(maxEventBytes, 1048576);
  async function* events() {
    for await (const chunk of body) {
      if (signal?.aborted) throw new HttpControlError("interrupted");
      let text: string;
      try { text = decoder.decode(chunk, {stream: true}); } catch { throw new HttpControlError("protocol"); }
      buffer += text;
      bytes = Math.max(bytes, new TextEncoder().encode(buffer).length);
      if (bytes > limit) throw new HttpControlError("limit");
      let match = buffer.match(/\r?\n\r?\n/);
      while (match?.index !== undefined) {
        const block = buffer.slice(0, match.index);
        buffer = buffer.slice(match.index + match[0].length);
        bytes = 0;
        const data = block.split(/\r?\n/).filter(line => line.startsWith("data:"))
          .map(line => line.slice(5).trimStart()).join("\n");
        if (data) {
          try { yield JSON.parse(data); } catch { throw new HttpControlError("protocol"); }
        }
        match = buffer.match(/\r?\n\r?\n/);
      }
    }
    try { decoder.decode(); } catch { throw new HttpControlError("protocol"); }
    if (buffer.trim() && !signal?.aborted) throw new HttpControlError("protocol");
  }
  yield* events();
}
