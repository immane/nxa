import test from "node:test";
import assert from "node:assert/strict";
import { renderMarkdown } from "../../markdown.js";

test("renders common Markdown blocks and links safely", () => {
  const html = renderMarkdown("# Title\n\n**bold** and [site](https://example.com)\n\n```js\nconst x = 1;\n```\n");
  assert.match(html, /<h1>Title<\/h1>/);
  assert.match(html, /<strong>bold<\/strong>/);
  assert.match(html, /href="https:\/\/example.com"/);
  assert.match(html, /target="_blank"/);
  assert.match(html, /rel="noopener noreferrer"/);
  assert.match(html, /<pre><code class="language-js">/);
});

test("escapes raw HTML and rejects active URLs", () => {
  const html = renderMarkdown("<script>alert(1)</script>\n\n[bad](javascript:alert(1))\n\n![x](data:text/html,boom)");
  assert.equal(html.includes("<script>"), false);
  assert.match(html, /&lt;script&gt;/);
  assert.equal(html.includes("<a "), false);
  assert.equal(html.includes("<img"), false);
});
