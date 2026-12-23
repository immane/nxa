import test from "node:test";
import assert from "node:assert/strict";
import { bindWorkspacePreviewLinks, parsePreviewAddress } from "../preview-links.js";

test("clicks in assistant prose open allowed guest preview URLs with their path and query", () => {
  const doc = Object.assign(new EventTarget(), { location: new URL("http://localhost:3000/nxa-web/") });
  const opened = [];
  const unbind = bindWorkspacePreviewLinks(doc, [3000, 8000, 8080], (target) => opened.push(target));

  function click(href, { assistant = true, trusted = true, type = "click", button = 0 } = {}) {
    const event = new Event(type, { cancelable: true });
    Object.defineProperties(event, {
      isTrusted: { value: trusted },
      button: { value: button },
      target: {
        value: {
          closest(selector) {
            assert.equal(selector, ".message.assistant .prose a[href]");
            return assistant ? new URL(href) : null;
          },
        },
      },
    });
    doc.dispatchEvent(event);
    return event.defaultPrevented;
  }

  assert.equal(click("http://localhost:8000"), true);
  assert.equal(click("http://localhost:8080/hello.html?p=10", { type: "auxclick", button: 1 }), true);
  assert.equal(click("http://127.0.0.1:8000/other"), true);
  assert.equal(click("http://localhost:8000/", { type: "auxclick", button: 2 }), false);
  assert.equal(click("http://localhost:8000/", { trusted: false }), false);
  assert.equal(click("http://localhost:8000/", { assistant: false }), false);
  for (const url of [
    "http://localhost:8001/hello.html?p=10",
    "http://localhost:3000/",
    "http://localhost:8000//example.com/",
    "http://user@localhost:8000/",
    "http://localhost.example.com:8000/",
    "https://localhost:8000/",
  ]) {
    assert.equal(click(url), false);
  }

  unbind();
  assert.equal(click("http://localhost:8000/"), false);
  assert.deepEqual(opened, [
    { port: 8000, path: "/" },
    { port: 8080, path: "/hello.html?p=10" },
    { port: 8000, path: "/other" },
  ]);
});

test("the preview address accepts custom ports only when the guest advertises them", () => {
  assert.equal(parsePreviewAddress("http://localhost:8001/hello.html?p=10", [8000]), null);
  assert.deepEqual(parsePreviewAddress("localhost:8001/hello.html?p=10", [8001]), {
    port: 8001,
    path: "/hello.html?p=10",
  });
});
