import test from "node:test";
import assert from "node:assert/strict";
import { guardOwnOriginNavigation } from "../../../components/inputGuards.js";

const SHELL_URL = "http://localhost:3000/nxa-web/index.html?bridge=2&defaultTheme=matrix";

function makeView() {
  const doc = new EventTarget();
  const navigation = new EventTarget();
  const location = new URL(SHELL_URL);
  return {
    doc,
    navigation,
    view: {
      document: doc,
      navigation,
      location: {
        href: location.href,
        origin: location.origin,
        pathname: location.pathname,
        search: location.search,
      },
    },
  };
}

function anchor(href) {
  return {
    nodeType: 1,
    href,
    getAttribute(name) { return name === "href" ? href : null; },
    matches(selector) { return selector === "a[href]"; },
  };
}

function clickEvent(node, { type = "click", button = 0, path = [node] } = {}) {
  const event = new Event(type, { cancelable: true });
  Object.defineProperties(event, {
    target: { value: node },
    button: { value: button },
    composedPath: { value: () => path },
  });
  return event;
}

function dispatch(doc, event) {
  doc.dispatchEvent(event);
  return event.defaultPrevented;
}

test("embedded Web shell blocks same-origin document navigation but allows fragments and external links", () => {
  const { doc, view } = makeView();
  const release = guardOwnOriginNavigation(view);

  assert.equal(dispatch(doc, clickEvent(anchor("http://localhost:3000/"))), true);
  assert.equal(dispatch(doc, clickEvent(anchor("/"))), true);
  assert.equal(dispatch(doc, clickEvent(anchor("/docs?q=1"))), true);
  assert.equal(dispatch(doc, clickEvent(anchor("/nxa-web/index.html?bridge=2&defaultTheme=matrix"))), false);
  assert.equal(dispatch(doc, clickEvent(anchor("#main"))), false);
  assert.equal(dispatch(doc, clickEvent(anchor("https://example.com/"))), false);
  assert.equal(dispatch(doc, clickEvent(anchor("nxa://sign-in"))), false);
  assert.equal(dispatch(doc, clickEvent(anchor("/"), { type: "auxclick", button: 1 })), true);
  assert.equal(dispatch(doc, clickEvent(anchor("/"), { type: "auxclick", button: 2 })), false);

  const host = { nodeType: 1, closest: () => null, matches: () => false };
  const inner = anchor("/");
  assert.equal(dispatch(doc, clickEvent(host, { path: [inner, host] })), true);

  const form = {
    nodeType: 1,
    tagName: "FORM",
    getAttribute(name) { return name === "action" ? "/" : null; },
  };
  const submit = new Event("submit", { cancelable: true });
  Object.defineProperties(submit, { target: { value: form } });
  assert.equal(dispatch(doc, submit), true);

  release();
  assert.equal(dispatch(doc, clickEvent(anchor("/"))), false);
});

test("embedded Web shell navigation guard ignores non-cancelable and external navigations", () => {
  const { doc, view } = makeView();
  const release = guardOwnOriginNavigation(view);
  const navigateTo = (url, cancelable = true) => {
    const event = new Event("navigate", { cancelable });
    Object.defineProperties(event, { destination: { value: { url } } });
    view.navigation.dispatchEvent(event);
    return event.defaultPrevented;
  };
  assert.equal(navigateTo("http://localhost:3000/"), true);
  assert.equal(navigateTo("http://localhost:3000/nxa-web/index.html?bridge=2&defaultTheme=matrix"), false);
  assert.equal(navigateTo("https://example.com/"), false);
  assert.equal(navigateTo("http://localhost:3000/", false), false);
  release();
  assert.equal(dispatch(doc, clickEvent(anchor("/"))), false);
});
