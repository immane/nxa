// nxa QuickJS CGI and JSON storage helper.
// Loaded before a guest .qjs script by /usr/bin/nxa-qjs.
"use strict";

(function () {
  const MAX_BODY_BYTES = 65536;
  const MAX_RESPONSE_BYTES = 1024 * 1024;
  const DATA_ROOT = "/workspace/data";

  function env(name) {
    return std.getenv(name) || "";
  }

  function decodePart(value) {
    try {
      return decodeURIComponent(value.replace(/\+/g, " "));
    } catch (_error) {
      return value;
    }
  }

  function mapFromPairs(text) {
    const result = Object.create(null);
    if (!text) return result;
    for (const part of String(text).split("&")) {
      if (!part) continue;
      const equals = part.indexOf("=");
      const rawKey = equals < 0 ? part : part.slice(0, equals);
      const rawValue = equals < 0 ? "" : part.slice(equals + 1);
      const key = decodePart(rawKey);
      const value = decodePart(rawValue);
      if (Object.prototype.hasOwnProperty.call(result, key)) {
        if (Array.isArray(result[key])) result[key].push(value);
        else result[key] = [result[key], value];
      } else {
        result[key] = value;
      }
    }
    return result;
  }

  function parseCookies(text) {
    const result = Object.create(null);
    if (!text) return result;
    for (const part of String(text).split(";")) {
      const trimmed = part.trim();
      if (!trimmed) continue;
      const equals = trimmed.indexOf("=");
      const key = equals < 0 ? trimmed : trimmed.slice(0, equals).trim();
      const rawValue = equals < 0 ? "" : trimmed.slice(equals + 1).trim();
      if (key) result[key] = decodePart(rawValue);
    }
    return result;
  }

  function parseHeaders(environ) {
    const result = Object.create(null);
    if (environ && typeof environ === "object") {
      for (const name of Object.keys(environ)) {
        if (!name.startsWith("HTTP_")) continue;
        const header = name.slice(5).toLowerCase().replace(/_/g, "-");
        result[header] = String(environ[name]);
      }
    }
    const contentType = env("CONTENT_TYPE");
    if (contentType) result["content-type"] = contentType;
    const contentLength = env("CONTENT_LENGTH");
    if (contentLength) result["content-length"] = contentLength;
    return result;
  }

  function readRequestBody() {
    const rawLength = env("CONTENT_LENGTH");
    const declared = /^\d+$/.test(rawLength) ? Number(rawLength) : 0;
    if (declared > MAX_BODY_BYTES) {
      return { body: "", bodyTooLarge: true };
    }
    if (declared <= 0) {
      return { body: "", bodyTooLarge: false };
    }
    const body = std.in.readAsString() || "";
    return { body: body, bodyTooLarge: false };
  }

  const environ = std.getenviron ? std.getenviron() : null;
  const parsed = readRequestBody();
  const query = mapFromPairs(env("QUERY_STRING"));
  const form = env("CONTENT_TYPE").toLowerCase().includes("application/x-www-form-urlencoded")
    ? mapFromPairs(parsed.body)
    : Object.create(null);
  const request = {
    method: env("REQUEST_METHOD"),
    path: env("SCRIPT_NAME"),
    pathInfo: env("PATH_INFO"),
    uri: env("REQUEST_URI"),
    contentType: env("CONTENT_TYPE"),
    query: query,
    form: form,
    cookies: parseCookies(env("HTTP_COOKIE")),
    headers: parseHeaders(environ),
    body: parsed.body,
    bodyTooLarge: parsed.bodyTooLarge,
    json: function () {
      if (request.bodyTooLarge) throw new Error("request body exceeds 65536 bytes");
      if (!request.body) return null;
      try {
        return JSON.parse(request.body);
      } catch (error) {
        throw new Error("invalid JSON request body: " + error.message);
      }
    },
  };

  function utf8Length(text) {
    let bytes = 0;
    for (let i = 0; i < text.length; i += 1) {
      const code = text.charCodeAt(i);
      if (code < 0x80) bytes += 1;
      else if (code < 0x800) bytes += 2;
      else if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
        const next = text.charCodeAt(i + 1);
        if (next >= 0xdc00 && next <= 0xdfff) {
          bytes += 4;
          i += 1;
        } else {
          bytes += 3;
        }
      } else bytes += 3;
    }
    return bytes;
  }

  function statusText(status) {
    const reasons = {
      200: "OK",
      201: "Created",
      202: "Accepted",
      204: "No Content",
      301: "Moved Permanently",
      302: "Found",
      303: "See Other",
      304: "Not Modified",
      307: "Temporary Redirect",
      308: "Permanent Redirect",
      400: "Bad Request",
      401: "Unauthorized",
      403: "Forbidden",
      404: "Not Found",
      405: "Method Not Allowed",
      409: "Conflict",
      413: "Payload Too Large",
      415: "Unsupported Media Type",
      422: "Unprocessable Entity",
      429: "Too Many Requests",
      500: "Internal Server Error",
      501: "Not Implemented",
    };
    return reasons[status] || "Status";
  }

  function copyHeaders(headers, defaultType) {
    const result = {};
    let hasType = false;
    if (headers && typeof headers === "object") {
      for (const key of Object.keys(headers)) {
        const value = headers[key];
        if (value === undefined || value === null) continue;
        if (String(key).toLowerCase() === "content-type") hasType = true;
        result[key] = String(value);
      }
    }
    if (!hasType && defaultType) result["Content-Type"] = defaultType;
    return result;
  }

  const web = {
    request: request,
    query: request.query,
    form: request.form,
    cookies: request.cookies,
    headers: request.headers,
    sent: false,

    send: function (status, headers, body) {
      if (web.sent) throw new Error("response already sent");
      let code = Number(status);
      if (!Number.isInteger(code) || code < 100 || code > 599) code = 200;
      let text = body === undefined || body === null ? "" : String(body);
      if (utf8Length(text) > MAX_RESPONSE_BYTES) {
        throw new Error("response body exceeds 1048576 bytes");
      }
      const normalized = copyHeaders(headers, "text/html; charset=utf-8");
      let hasCache = false;
      for (const key of Object.keys(normalized)) {
        if (key.toLowerCase() === "cache-control") hasCache = true;
      }
      if (!hasCache) normalized["Cache-Control"] = "no-store";
      const lines = [];
      if (code !== 200) lines.push("Status: " + code + " " + statusText(code));
      for (const key of Object.keys(normalized)) {
        const safeKey = String(key).replace(/[\r\n:]/g, "");
        if (!safeKey) continue;
        const safeValue = String(normalized[key]).replace(/[\r\n]+/g, " ");
        lines.push(safeKey + ": " + safeValue);
      }
      web.sent = true;
      std.out.puts(lines.join("\r\n") + "\r\n\r\n" + text);
      std.out.flush();
    },

    html: function (body, status, headers) {
      web.send(status || 200, copyHeaders(headers, "text/html; charset=utf-8"), body);
    },

    text: function (body, status, headers) {
      web.send(status || 200, copyHeaders(headers, "text/plain; charset=utf-8"), body);
    },

    json: function (value, status, headers) {
      let text = JSON.stringify(value);
      if (text === undefined) text = "null";
      web.send(status || 200, copyHeaders(headers, "application/json; charset=utf-8"), text);
    },

    redirect: function (location, status) {
      web.send(status || 302, { Location: String(location) }, "");
    },

    dataPath: function (name) {
      if (typeof name !== "string" || !/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(name)) {
        throw new Error("data name must use letters, digits, '.', '_' or '-'");
      }
      if (name.endsWith(".json")) return DATA_ROOT + "/" + name;
      return DATA_ROOT + "/" + name + ".json";
    },

    readJson: function (name, fallback) {
      const text = std.loadFile(web.dataPath(name));
      if (text === null || text === undefined) return fallback;
      try {
        return JSON.parse(text);
      } catch (error) {
        throw new Error("invalid JSON data: " + error.message);
      }
    },

    writeJson: function (name, value) {
      const directory = os.mkdir(DATA_ROOT, 0o755);
      if (directory !== 0 && directory !== -17) {
        throw new Error("cannot create " + DATA_ROOT);
      }
      const path = web.dataPath(name);
      const text = JSON.stringify(value, null, 2);
      if (text === undefined) throw new Error("value is not JSON serializable");
      const suffix = Date.now().toString(36) + "." + Math.floor(Math.random() * 0x100000000).toString(36);
      const temporary = path + ".tmp." + suffix;
      const file = std.open(temporary, "w");
      if (!file) throw new Error("cannot write " + path);
      file.puts(text + "\n");
      const failed = file.error();
      const closeResult = file.close();
      if (failed || closeResult !== 0) {
        os.remove(temporary);
        throw new Error("cannot write " + path);
      }
      if (os.rename(temporary, path) !== 0) {
        os.remove(temporary);
        throw new Error("cannot replace " + path);
      }
      return value;
    },

    updateJson: function (name, fallback, update) {
      if (typeof update !== "function") throw new TypeError("update must be a function");
      const current = web.readJson(name, fallback);
      const next = update(current);
      if (next === undefined) throw new Error("update callback returned undefined");
      web.writeJson(name, next);
      return next;
    },
  };

  globalThis.web = web;
}());
