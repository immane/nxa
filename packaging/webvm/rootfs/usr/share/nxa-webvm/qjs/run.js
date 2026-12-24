// Entry point for /usr/bin/nxa-qjs. It loads web.js first, then runs the
// requested classic script and turns uncaught errors into a CGI response.
"use strict";

(function () {
  function logToStderr() {
    const parts = [];
    for (let i = 0; i < arguments.length; i += 1) {
      const value = arguments[i];
      try {
        parts.push(typeof value === "string" ? value : JSON.stringify(value));
      } catch (_error) {
        parts.push(String(value));
      }
    }
    std.err.puts(parts.join(" ") + "\n");
  }
  if (typeof console === "object" && console) console.log = logToStderr;
  if (typeof print === "function") globalThis.print = logToStderr;

  const target = std.getenv("SCRIPT_FILENAME") || (scriptArgs.length > 1 ? scriptArgs[1] : "");
  if (!target) {
    std.err.puts("nxa-qjs: no script file specified\n");
    std.exit(2);
    return;
  }
  if (scriptArgs.length > 1) globalThis.scriptArgs = scriptArgs.slice(1);
  try {
    std.loadScript(target);
  } catch (error) {
    const message = error && error.stack !== undefined ? String(error.stack) : String(error);
    if (globalThis.web && !globalThis.web.sent) {
      try {
        web.text("JavaScript error\n" + message + "\n", 500);
      } catch (_ignored) {
        std.err.puts("nxa-qjs: " + message + "\n");
      }
    } else {
      std.err.puts("nxa-qjs: " + message + "\n");
    }
    std.exit(1);
  }
}());
