import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const webSource = fs.readFileSync(
  path.join(root, "packaging/webvm/rootfs/usr/share/nxa-webvm/qjs/web.js"),
  "utf8",
);
const runSource = fs.readFileSync(
  path.join(root, "packaging/webvm/rootfs/usr/share/nxa-webvm/qjs/run.js"),
  "utf8",
);
const instructions = fs.readFileSync(
  path.join(root, "website/demo/workspace-instructions.md"),
  "utf8",
);
const buildScript = fs.readFileSync(
  path.join(root, "scripts/webvm/build-p1-inner.sh"),
  "utf8",
);
const wrapper = fs.readFileSync(
  path.join(root, "packaging/webvm/rootfs/usr/bin/nxa-qjs"),
  "utf8",
);
const httpdConfig = fs.readFileSync(
  path.join(root, "packaging/webvm/rootfs/etc/httpd.conf"),
  "utf8",
);
const busyboxConfig = fs.readFileSync(
  path.join(root, "packaging/webvm/busybox.config"),
  "utf8",
);

function createGuest({
  env = {},
  stdin = "",
  closeResult = 0,
  files = new Map(),
  directories = new Set(["/workspace"]),
} = {}) {
  const output = [];
  const errors = [];
  let flushed = 0;
  const pending = new Map();
  const exits = [];

  const std = {
    getenv(name) {
      return Object.prototype.hasOwnProperty.call(env, name) ? env[name] : undefined;
    },
    getenviron() {
      return { ...env };
    },
    in: {
      readAsString() {
        return stdin;
      },
    },
    out: {
      puts(text) {
        output.push(String(text));
      },
      flush() {
        flushed += 1;
      },
    },
    err: {
      puts(text) {
        errors.push(String(text));
      },
    },
    loadFile(filename) {
      return files.has(filename) ? files.get(filename) : null;
    },
    open(filename, mode) {
      assert.equal(mode, "w");
      pending.set(filename, "");
      return {
        puts(text) {
          pending.set(filename, pending.get(filename) + String(text));
        },
        error() {
          return false;
        },
        close() {
          files.set(filename, pending.get(filename));
          pending.delete(filename);
          return closeResult;
        },
      };
    },
    exit(code) {
      exits.push(code);
      throw new Error(`exit:${code}`);
    },
  };

  const os = {
    getpid() {
      return 1234;
    },
    mkdir(directory) {
      if (directories.has(directory)) return -17;
      directories.add(directory);
      return 0;
    },
    rename(source, destination) {
      if (!files.has(source)) return -2;
      files.set(destination, files.get(source));
      files.delete(source);
      return 0;
    },
    remove(filename) {
      return files.delete(filename) ? 0 : -2;
    },
  };

  const context = vm.createContext({ std, os });
  vm.runInContext(webSource, context, { filename: "web.js" });
  return {
    context,
    std,
    files,
    directories,
    output,
    errors,
    exits,
    get flushed() {
      return flushed;
    },
  };
}

function setEnv(target, values) {
  target.std.getenv = (name) => (
    Object.prototype.hasOwnProperty.call(values, name) ? values[name] : undefined
  );
  target.std.getenviron = () => ({ ...values });
}

test("workspace instructions stay within the injected 8 KiB limit", () => {
  assert.ok(Buffer.byteLength(instructions, "utf8") <= 8192);
  assert.match(instructions, /QuickJS endpoints and JSON data/);
  assert.match(instructions, /web\.readJson/);
});

test("WebVM build pins QuickJS and wires the CGI wrapper", () => {
  assert.match(buildScript, /QUICKJS_VERSION=2026-06-04/);
  assert.match(
    buildScript,
    /QUICKJS_SOURCE_SHA256=b376e839b322978313d929fd20663b11ba58b75df5a46c126dd19ea2fa70ad2a/,
  );
  assert.match(buildScript, /install -D -m 0755 "\$QJS_BINARY" "\$ROOTFS\/usr\/bin\/qjs"/);
  assert.match(wrapper, /\/usr\/bin\/bwrap/);
  assert.match(wrapper, /\/usr\/bin\/qjs --std/);
  assert.match(httpdConfig, /^\*\.qjs:\/usr\/bin\/nxa-qjs$/m);
  assert.match(busyboxConfig, /^CONFIG_FEATURE_HTTPD_CGI=y$/m);
  assert.match(busyboxConfig, /^CONFIG_FEATURE_HTTPD_CONFIG_WITH_SCRIPT_INTERPR=y$/m);
});

test("QuickJS CGI helper parses requests and emits JSON responses", () => {
  const guest = createGuest({
    env: {
      REQUEST_METHOD: "POST",
      SCRIPT_NAME: "/api.qjs",
      PATH_INFO: "/item",
      REQUEST_URI: "/api.qjs/item?name=A%20B&tag=one&tag=two",
      QUERY_STRING: "name=A%20B&tag=one&tag=two",
      HTTP_COOKIE: "sid=abc123; theme=dark",
      HTTP_X_DEMO: "yes",
      CONTENT_TYPE: "application/json",
      CONTENT_LENGTH: "12",
    },
    stdin: '{"x": 1}\n',
  });
  const result = vm.runInContext(`
    const payload = web.request.json();
    web.json({ ok: true, payload, query: web.query, cookies: web.request.cookies });
  `, guest.context);
  assert.equal(result, undefined);
  assert.equal(guest.flushed, 1);
  assert.equal(guest.output.length, 1);
  const [headers, body] = guest.output[0].split("\r\n\r\n");
  assert.match(headers, /Content-Type: application\/json; charset=utf-8/);
  assert.match(headers, /Cache-Control: no-store/);
  const parsed = JSON.parse(body);
  assert.deepEqual(parsed.payload, { x: 1 });
  assert.equal(parsed.query.name, "A B");
  assert.deepEqual(Array.from(parsed.query.tag), ["one", "two"]);
  assert.equal(parsed.cookies.sid, "abc123");
  const request = vm.runInContext("web.request", guest.context);
  assert.equal(request.method, "POST");
  assert.equal(request.path, "/api.qjs");
  assert.equal(request.pathInfo, "/item");
  assert.equal(request.headers["x-demo"], "yes");
  assert.equal(request.headers["content-type"], "application/json");
});

test("QuickJS CGI helper parses urlencoded form bodies", () => {
  const guest = createGuest({
    env: {
      REQUEST_METHOD: "POST",
      CONTENT_TYPE: "application/x-www-form-urlencoded;charset=UTF-8",
      CONTENT_LENGTH: "30",
    },
    stdin: "name=A+B&tag=one&tag=two&blank=",
  });
  const form = vm.runInContext("web.request.form", guest.context);
  assert.equal(form.name, "A B");
  assert.deepEqual(Array.from(form.tag), ["one", "two"]);
  assert.equal(form.blank, "");
  assert.equal(vm.runInContext("web.form", guest.context), form);
});

test("QuickJS CGI helper puts non-200 status first and rejects duplicate sends", () => {
  const guest = createGuest({ env: { REQUEST_METHOD: "GET" } });
  vm.runInContext(`
    web.json({ missing: true }, 404, { "Set-Cookie": "sid=next" });
  `, guest.context);
  const response = guest.output[0];
  assert.ok(response.startsWith("Status: 404 Not Found\r\n"));
  assert.match(response, /Set-Cookie: sid=next/);
  assert.throws(
    () => vm.runInContext('web.text("again")', guest.context),
    /response already sent/,
  );
});

test("QuickJS CGI redirect emits a status line and Location header", () => {
  const guest = createGuest({ env: { REQUEST_METHOD: "GET" } });
  vm.runInContext('web.redirect("/next?x=1");', guest.context);
  const response = guest.output[0];
  assert.ok(response.startsWith("Status: 302 Found\r\n"));
  assert.match(response, /Location: \/next\?x=1/);
});

test("QuickJS CGI helper enforces response size and body limits", () => {
  const tooLarge = createGuest({
    env: { REQUEST_METHOD: "POST", CONTENT_LENGTH: "65537" },
    stdin: "ignored",
  });
  const request = vm.runInContext("web.request", tooLarge.context);
  assert.equal(request.bodyTooLarge, true);
  assert.equal(request.body, "");
  assert.throws(
    () => vm.runInContext("web.request.json()", tooLarge.context),
    /exceeds 65536 bytes/,
  );

  const oversized = createGuest({ env: { REQUEST_METHOD: "GET" } });
  assert.throws(
    () => vm.runInContext('web.text("a".repeat(1048577))', oversized.context),
    /exceeds 1048576 bytes/,
  );
});

test("a failed close preserves the last JSON file and removes the temporary file", () => {
  const original = ["/workspace/data/items.json", "[1]"];
  const guest = createGuest({ files: new Map([original]), closeResult: -28 });
  assert.throws(() => guest.context.web.writeJson("items", [2]), /cannot write/);
  assert.deepEqual([...guest.files], [original]);
});

test("QuickJS JSON data helper saves atomically and validates names", () => {
  const guest = createGuest({ env: {} });
  vm.runInContext(`
    const initial = web.readJson("items", []);
    web.writeJson("items", initial.concat([{ name: "one" }]));
    web.updateJson("items", [], (items) => {
      items.push({ name: "two" });
      return items;
    });
  `, guest.context);
  assert.ok(guest.directories.has("/workspace/data"));
  const stored = JSON.parse(guest.files.get("/workspace/data/items.json"));
  assert.deepEqual(stored, [{ name: "one" }, { name: "two" }]);
  assert.equal(
    [...guest.files.keys()].some((name) => name.startsWith("/workspace/data/items.json.tmp.")),
    false,
  );
  assert.throws(
    () => vm.runInContext('web.readJson("../secret", null)', guest.context),
    /data name/,
  );
});

test("nxa-qjs runner turns an uncaught script error into a 500 response", () => {
  const guest = createGuest({
    env: { SCRIPT_FILENAME: "/workspace/site/api.qjs", REQUEST_METHOD: "GET" },
  });
  guest.std.loadScript = () => {
    throw new Error("boom");
  };
  guest.context.scriptArgs = ["run.js", "api.qjs"];
  assert.throws(
    () => vm.runInContext(runSource, guest.context, { filename: "run.js" }),
    /exit:1/,
  );
  assert.equal(guest.exits[0], 1);
  assert.match(guest.output[0], /^Status: 500 Internal Server Error\r\n/);
  assert.match(guest.output[0], /JavaScript error\nError: boom/);
});
