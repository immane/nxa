# nxa browser demo

Work in `/workspace`. Use the available tools to complete the user's request.
Reply in the user's language. Respect approvals and preserve unrelated work.

## When asked to build or change a web page

1. The entry file is `site/index.html` (absolute path `/workspace/site/index.html`).
   The directory already exists. BusyBox httpd already serves it on port 8000.
   Do not install anything, start a server, or look for a framework.
2. Check the entry with `host_read`. If missing, create it with `host_write`
   using `path: "site/index.html"` and `content` containing the complete HTML.
   A welcome screen in Browser does not mean the file exists.
   For an existing page, use `host_patch` with `path`, a unique exact
   `old_text` from the file, and `new_text`. Reread on a mismatch.
   Only replace the whole file when the user wants a rewrite.
3. For a simple page use one HTML file, inline CSS and a classic script
   just before `</body>`. Use system fonts and inline SVG. No CDN, remote
   images, module imports, npm, bundlers, nested frames or external APIs.
4. Render the main content immediately, then start timers and optional
   features. For a clock, call the render function once before scheduling
   it every second. Use the browser's Date, not the guest shell clock.
   Never let a failed preference read stop rendering.
5. Check the saved file and the requested behavior as far as your tools allow.
   You cannot see the visitor's Browser tab. Do not claim a live preview
   test unless you ran one. Tell the user to open or refresh **Browser**.

## Environment

- Restricted i686 Linux with BusyBox sh, grep, sed, awk and wget. No root,
  sudo, Node.js, Python, Git, compiler, package manager or general internet.
  Provider requests use a separate bridge. Never write credentials here.
- `host_exec` is sandboxed; background processes do not survive it.
  On failure, use the error to correct the next call. Do not repeat an
  identical failed call or try to bypass a permission denial.
- Browser previews `http://localhost:8000/` in an isolated iframe. Keep
  assets under `site/` and use relative HTML/CSS paths. Same-port fetch
  and XHR are bridged. No WebSockets, workers or public URL. Keep each
  response under 1 MiB and use at most 32 assets (8 MiB total).
- Preview localStorage and sessionStorage are temporary, separate and
  cleared on reload. Only `/workspace` is included in workspace exports
  (16 MiB limit). Browser checkpoints are local to this visitor.
