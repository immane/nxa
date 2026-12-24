"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { createGuestVmClient } from "../lib/vm/client.js";
import { GuestPreviewSession } from "../lib/vm/preview.js";
import { createPreviewEffects } from "../lib/vm/preview-effects.js";
import { observeSiteLayout } from "../lib/vm/preview-site.js";
import { bindWorkspacePreviewLinks, parsePreviewAddress, WORKSPACE_PREVIEW_PORT } from "../lib/vm/preview-links.js";
import { useI18n } from "./I18n";
import DemoPrompts from "./DemoPrompts";
import { containWheel, guardEmbeddedView } from "./inputGuards";
import VmFilesPanel from "./VmFilesPanel";
import { useVmDialog } from "./VmDialog";

const VIEWS = [
  { id: "terminal", labelKey: "demo.terminal", fallback: "Terminal", channel: 1 },
  { id: "web", labelKey: "demo.web", fallback: "App" },
  { id: "browser", labelKey: "demo.browser", fallback: "Preview" },
  { id: "files", labelKey: "demo.files", fallback: "Files" },
  { id: "shell", labelKey: "demo.shell", fallback: "Shell", channel: 2 },
];

function statusText(state, status, t) {
  switch (state) {
    case "loading":
    case "starting": return t("demo.starting", "starting VM…");
    case "booting": return t("demo.boot", "booting Linux…");
    case "installing": return t("demo.install", "installing nxa…");
    case "restoring": return t("demo.restore", "restoring checkpoint…");
    case "ready": return t("demo.ready", "guest ready");
    case "unavailable": return t("demo.unavailable", "WebVM assets are not published on this preview.");
    case "error": return status?.message || t("demo.saveFailed", "VM could not start");
    default: return status?.message || state || t("demo.starting", "starting VM…");
  }
}

function PanelLoader({ web = false, children }) {
  return (
    <div className="vm-loader" role="status">
      <svg viewBox="0 0 80 60" aria-hidden="true">
        <rect x="3" y="3" width="74" height="54" rx="7" strokeOpacity=".55" />
        <path d="M3 17h74" strokeOpacity=".35" />
        <path d="M12 10h1m6 0h1m6 0h1" strokeWidth="3" />
        {web ? (
          <>
            <rect x="12" y="26" width="15" height="22" rx="2" fill="currentColor" opacity=".35" />
            <path className="vm-loader-lines" d="M36 28h31M36 37h25M36 46h16" strokeWidth="3" />
          </>
        ) : (
          <>
            <path d="m20 29 9 8-9 8" strokeWidth="3" />
            <path className="vm-loader-cursor" d="M37 45h14" strokeWidth="3" />
          </>
        )}
      </svg>
      <span>{children}</span>
      <div className="vm-loader-track" aria-hidden="true" />
    </div>
  );
}

function normalizePreviewPath(value) {
  const trimmed = String(value || "").trim();
  if (!trimmed) return "/";
  return trimmed.startsWith("/") ? trimmed : `/${trimmed}`;
}

function previewAddress(port, path) {
  return `http://localhost:${port}${normalizePreviewPath(path)}`;
}

function BrowserPanel({ client, active, t, refreshKey = 0, previewTarget, appearance, onSite, onVisualsActive, workspaceRef, fullscreenMode }) {
  const allowedPorts = Array.isArray(client.config?.allowedPorts)
    ? client.config.allowedPorts.filter((port) => Number.isInteger(port) && port > 0 && port < 65536)
    : [];
  const defaultPort = allowedPorts.includes(WORKSPACE_PREVIEW_PORT)
    ? WORKSPACE_PREVIEW_PORT
    : (allowedPorts[0] ?? WORKSPACE_PREVIEW_PORT);
  const [activated, setActivated] = useState(active);
  const [address, setAddress] = useState(() => previewAddress(defaultPort, "/"));
  const [applied, setApplied] = useState({ port: defaultPort, path: "/", nonce: 0 });
  const [session, setSession] = useState(null);
  const [theme, setTheme] = useState(null);
  const [effectsActive, setEffectsActive] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const containerRef = useRef(null);
  const siteLayout = useRef(null);
  const hasPorts = allowedPorts.length > 0;

  useEffect(() => {
    if (active) setActivated(true);
  }, [active]);

  useEffect(() => {
    if (!refreshKey) return;
    setApplied((current) => ({ ...current, renderedBy: null, nonce: current.nonce + 1 }));
  }, [refreshKey]);

  useEffect(() => {
    if (!previewTarget) return;
    setAddress(previewAddress(previewTarget.port, previewTarget.path));
    setApplied((current) => ({ ...previewTarget, nonce: current.nonce + 1 }));
  }, [previewTarget]);

  useEffect(() => {
    if (!activated || !hasPorts) return undefined;
    const container = containerRef.current;
    if (!container) return undefined;
    const title = `${t("demo.browser", "Preview")} · ${previewAddress(applied.port, "/")}`;
    let next;
    try {
      next = new GuestPreviewSession({
        client,
        container,
        port: applied.port,
        title,
        onNavigate: (nextPath, { rendered = false } = {}) => {
          const path = normalizePreviewPath(nextPath);
          setAddress(previewAddress(applied.port, path));
          setApplied((current) => ({
            ...current,
            path,
            renderedBy: rendered ? next : null,
            nonce: current.nonce + 1,
          }));
        },
      });
    } catch (sessionError) {
      setError(sessionError instanceof Error ? sessionError.message : String(sessionError));
      return undefined;
    }
    setError("");
    setSession(next);
    return () => {
      next.dispose();
      setSession((current) => (current === next ? null : current));
    };
    // Locale switches should not reload an already-mounted preview.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activated, hasPorts, client, applied.port]);

  useEffect(() => {
    if (!session || session.disposed) return;
    session.onTheme = setTheme;
    session.onSite = onSite;
    session.effects = createPreviewEffects(setEffectsActive, workspaceRef.current);
    const observer = observeSiteLayout((snapshot) => session.updateSiteLayout(snapshot));
    siteLayout.current = observer;
    return () => {
      observer.dispose();
      siteLayout.current = null;
      session.clearVisuals();
      session.effects.dispose();
      session.effects = null;
      session.onTheme = null;
      session.onSite = null;
    };
  }, [session, onSite, workspaceRef]);

  useEffect(() => {
    siteLayout.current?.schedule();
  }, [appearance, theme, active, fullscreenMode]);

  const visualsActive = Boolean(theme || effectsActive);
  useEffect(() => {
    if (!visualsActive) return;
    onVisualsActive(true);
    return () => onVisualsActive(false);
  }, [visualsActive, onVisualsActive]);

  useEffect(() => {
    if (!theme) return;
    const { dataset, style } = document.body;
    dataset.previewTheme = "";
    for (const [key, value] of Object.entries(theme)) style.setProperty(`--preview-${key}`, value);
    return () => {
      delete dataset.previewTheme;
      for (const key of Object.keys(theme)) style.removeProperty(`--preview-${key}`);
    };
  }, [theme]);

  useEffect(() => {
    if (!session || session.disposed) return undefined;
    // A form response is already mounted. Only an explicit refresh should GET it.
    if (applied.renderedBy === session) {
      setLoading(false);
      setError("");
      return undefined;
    }
    let cancelled = false;
    setLoading(true);
    setError("");
    session.load(applied.path).then(() => {
      if (!cancelled) setLoading(false);
    }).catch((loadError) => {
      if (cancelled) return;
      setLoading(false);
      setError(loadError instanceof Error ? loadError.message : String(loadError));
    });
    return () => { cancelled = true; };
  }, [session, applied.path, applied.nonce, applied.renderedBy]);

  if (!hasPorts) {
    return (
      <div className="vm-notice" role="status">
        {t("demo.browserUnavailable", "Browser preview requires a guest image with allowed preview ports.")}
      </div>
    );
  }

  const submit = (event) => {
    event.preventDefault();
    const next = parsePreviewAddress(address, allowedPorts);
    if (!next) {
      setError(t(
        "demo.browserInvalidAddress",
        "Enter an http://localhost URL on an allowed preview port.",
      ));
      return;
    }
    setAddress(previewAddress(next.port, next.path));
    setError("");
    setApplied((current) => ({ ...next, nonce: current.nonce + 1 }));
  };

  const refresh = () => {
    setAddress(previewAddress(applied.port, applied.path));
    setError("");
    setApplied((current) => ({ ...current, renderedBy: null, nonce: current.nonce + 1 }));
  };

  return (
    <div className="vm-browser-shell">
      <form className="vm-browser-bar" onSubmit={submit}>
        <button
          type="button"
          className="vm-browser-refresh"
          onClick={refresh}
          aria-label={t("demo.browserRefresh", "Refresh")}
          title={t("demo.browserRefresh", "Refresh")}
        >
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="M20 11a8 8 0 1 0-2.34 5.66M20 4v7h-7" />
          </svg>
        </button>
        <input
          type="text"
          inputMode="url"
          value={address}
          onChange={(event) => setAddress(event.target.value)}
          spellCheck={false}
          autoComplete="off"
          aria-label={t("demo.browserAddress", "Address")}
        />
        {(theme || effectsActive || appearance) && (
          <button
            type="button"
            className="vm-browser-reset-fx"
            aria-label={t("demo.browserResetTheme")}
            title={t("demo.browserResetTheme")}
            onClick={() => session.pauseVisuals()}
          >
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="M3 11a9 9 0 1 1 9 10 2 2 0 0 1-2-2c0-2 3-4 0-5H6a3 3 0 0 1-3-3Z" />
              <path d="M7 9h.5M12 6.5h.5M17 9h.5M16 14l4 4m0-4-4 4" />
            </svg>
          </button>
        )}
      </form>
      <div className="vm-browser-stage">
        <div ref={containerRef} className="vm-browser-content" />
        {loading && !error && (
          <PanelLoader web>{t("demo.browserLoading", "Loading guest preview…")}</PanelLoader>
        )}
        {error && <div className="vm-browser-status" role="alert">{error}</div>}
      </div>
    </div>
  );
}

function wrapIntroText(text, width) {
  const lines = [];
  let line = "";
  for (const char of String(text)) {
    if (char === "\n") {
      lines.push(line);
      line = "";
      continue;
    }
    if (line.length >= width) {
      const space = line.lastIndexOf(" ");
      if (space > width * 0.55) {
        lines.push(line.slice(0, space));
        line = `${line.slice(space + 1)}${char}`;
        continue;
      }
      lines.push(line);
      line = "";
    }
    line += char;
  }
  if (line) lines.push(line);
  return lines;
}

function shellIntro(t, cols) {
  const reset = "\x1b[0m";
  const width = Math.max(24, Math.min((cols || 80) - 2, 72));
  const divider = "─".repeat(Math.max(16, Math.min(width, 54)));
  // Match the five-row wordmark in crates/nxa-tui/src/render.rs.
  const art = [
    "██        ████████     ██      ██   ████████",
    "  ██      ██      ██     ██  ██           ██",
    "    ██    ██      ██       ██       ████████",
    "  ██      ██      ██     ██  ██     ██    ██",
    "██        ██      ██   ██      ██   ████████",
  ];
  const compact = cols < art[0].length;
  const lead = compact ? 3 : 6;
  const indent = compact || cols >= art[0].length + 2 ? "  " : "";
  const lines = art.map((row) => {
    const pixels = compact ? row.replace(/(.)./g, "$1") : row;
    return `${indent}\x1b[38;2;180;228;158m${pixels.slice(0, lead)}\x1b[38;2;249;249;245m${pixels.slice(lead)}${reset}`;
  });
  lines.push(
    `\x1b[1m\x1b[38;2;141;255;190m  Nano eXecution Agent${reset} \x1b[2m·${reset} \x1b[38;2;255;209;102m${t("hero.tagline")}${reset}`,
    `\x1b[2m\x1b[38;2;57;255;136m  ${divider}${reset}`,
    ...wrapIntroText(t("hero.lede"), width).map((line) => `\x1b[38;2;231;239;233m  ${line}${reset}`),
    ...wrapIntroText(t("demo.shellIntroHint"), width).map((line) => `\x1b[2m\x1b[38;2;164;179;172m  ${line}${reset}`),
  );
  return `${lines.join("\r\n")}\r\n\r\n`;
}

function TerminalPanel({ client, channel, restored, active, ariaLabel, t }) {
  const containerRef = useRef(null);
  const termRef = useRef(null);
  const fitRef = useRef(null);
  const ptyRef = useRef(null);
  const translateRef = useRef(t);
  translateRef.current = t;
  const [error, setError] = useState("");
  const [attached, setAttached] = useState(false);
  const [activated, setActivated] = useState(channel !== 2 || active);

  useEffect(() => {
    if (active) setActivated(true);
  }, [active]);

  useEffect(() => {
    if (!activated) return;
    let cancelled = false;
    let term = null;
    let fit = null;
    let observer = null;
    let pty = null;
    (async () => {
      try {
        const xtermModule = await import("@xterm/xterm");
        const fitModule = await import("@xterm/addon-fit");
        if (cancelled || !containerRef.current) return;
        const Terminal = xtermModule.Terminal ?? xtermModule.default?.Terminal;
        const FitAddon = fitModule.FitAddon ?? fitModule.default?.FitAddon;
        const style = getComputedStyle(containerRef.current);
        term = new Terminal({
          cursorBlink: true,
          convertEol: false,
          scrollback: 2000,
          fontFamily: style.fontFamily,
          fontSize: parseFloat(style.fontSize),
          lineHeight: 1.15,
          theme: {
            background: "#050706",
            foreground: "#e7efe9",
            cursor: "#39ff88",
            selectionBackground: "rgba(57,255,136,0.25)",
            black: "#07080a",
            red: "#ff6b6b",
            green: "#39ff88",
            yellow: "#ffd166",
            blue: "#7aa2ff",
            magenta: "#d58bff",
            cyan: "#6fe7e7",
            white: "#e7efe9",
          },
        });
        fit = new FitAddon();
        term.loadAddon(fit);
        term.open(containerRef.current);
        try { fit.fit(); } catch {}
        if (channel === 2) term.write(shellIntro(translateRef.current, term.cols));
        pty = await client.attachPty(channel);
        if (cancelled) {
          pty.detach().catch(() => {});
          term.dispose();
          return;
        }
        termRef.current = term;
        fitRef.current = fit;
        ptyRef.current = pty;
        if (containerRef.current) containerRef.current.__xterm = term;
        if (channel === 1 && restored) {
          // The guest resumes after TUI startup. Restore the alternate screen
          // and SGR mouse reporting before replaying its resize repaint.
          term.write("\x1b[?1049h\x1b[?1003h\x1b[?1006h");
        }
        if (pty.text) {
          // Hide the boot-time `exec /bin/sh -l` echo so the intro sits above the prompt.
          const output = channel === 2
            ? pty.text.replace(/^(?:[^\n]*\n)*?[^\n]*exec \/bin\/sh -l\r?\n/, "")
            : pty.text;
          if (output) term.write(output);
        }
        pty.onOutput = (text) => term?.write(text);
        term.onData((data) => {
          pty.send(data).catch((sendError) => {
            if (!cancelled) setError(sendError instanceof Error ? sendError.message : String(sendError));
          });
        });
        observer = new ResizeObserver(() => {
          if (!containerRef.current?.clientWidth || !termRef.current || !fitRef.current) return;
          try {
            fitRef.current.fit();
            ptyRef.current?.resize(termRef.current.rows, termRef.current.cols).catch(() => {});
          } catch {}
        });
        observer.observe(containerRef.current);
        pty.resize(term.rows, term.cols).catch(() => {});
        setAttached(true);
      } catch (attachError) {
        if (!cancelled) setError(attachError instanceof Error ? attachError.message : String(attachError));
      }
    })();
    return () => {
      cancelled = true;
      observer?.disconnect();
      if (term) {
        try { term.dispose(); } catch {}
      }
      if (pty) pty.detach().catch(() => {});
      termRef.current = null;
      fitRef.current = null;
      ptyRef.current = null;
      if (containerRef.current) delete containerRef.current.__xterm;
    };
  }, [activated, client, channel, restored]);

  useEffect(() => {
    if (!active) return;
    termRef.current?.focus();
    if (!fitRef.current) return;
    const timer = setTimeout(() => {
      try {
        fitRef.current?.fit();
        const term = termRef.current;
        if (term && ptyRef.current) ptyRef.current.resize(term.rows, term.cols).catch(() => {});
      } catch {}
    }, 40);
    return () => clearTimeout(timer);
  }, [active, attached]);

  return (
    <>
      <div ref={containerRef} className="vm-terminal" role="application" aria-label={ariaLabel} />
      {!attached && !error && <PanelLoader>{ariaLabel}…</PanelLoader>}
      {error ? <div className="vm-notice" role="alert">{error}</div> : null}
    </>
  );
}

function WebPanel({ client, active, t, ask, onOpenPreview }) {
  const [activated, setActivated] = useState(active);
  const [attempt, setAttempt] = useState(0);
  const [failureStage, setFailureStage] = useState("");

  useEffect(() => {
    if (active) setActivated(true);
  }, [active]);

  const retry = useCallback((stage) => {
    setFailureStage(stage);
    setAttempt((value) => value + 1);
  }, []);
  if (!activated) {
    return <PanelLoader web>{t("demo.webLoading")}</PanelLoader>;
  }
  if (attempt >= 2) {
    return (
      <div className="vm-notice" role="alert">
        <div>
          <p>{t("demo.webFailed")} <code>{failureStage}</code></p>
          <button type="button" className="btn" onClick={() => setAttempt(0)}>{t("demo.webRetry")}</button>
        </div>
      </div>
    );
  }
  return <WebFrame key={attempt} client={client} onFailure={retry} t={t} ask={ask}
    onOpenPreview={onOpenPreview} />;
}

function WebFrame({ client, onFailure, t, ask, onOpenPreview }) {
  const bindFrame = useRef(null);
  const frameGuard = useRef(null);
  const openPreviewRef = useRef(onOpenPreview);
  const [listening, setListening] = useState(false);
  const [connected, setConnected] = useState(false);
  const [promptTargets, setPromptTargets] = useState(null);

  useEffect(() => {
    openPreviewRef.current = onOpenPreview;
  }, [onOpenPreview]);

  useEffect(() => () => {
    frameGuard.current?.();
    frameGuard.current = null;
  }, []);

  useEffect(() => {
    // Every iframe starts request IDs at 1. Keep replies and cancellation local to this attempt.
    const pending = new Map();
    let disposed = false;
    let starting = true;
    let channel;
    let unbindPreviewLinks;
    let stage = "VM /health";
    const failStartup = () => {
      if (disposed || !starting) return;
      starting = false;
      onFailure(stage);
    };
    let timer = setTimeout(failStartup, 16000);
    const postToFrame = (message) => {
      if (!disposed) channel.postMessage(message);
    };
    const onMessage = (event) => {
      if (disposed) return;
      const message = event.data;
      if (!message || typeof message !== "object") return;
      if (message.type === "nxa-web-connection") {
        if (message.state === "ok") {
          starting = false;
          clearTimeout(timer);
          setConnected(true);
        } else if (message.state === "error") {
          failStartup();
        }
        return;
      }
      if (message.type === "nxa-web-abort") {
        const entry = pending.get(message.id);
        if (entry) {
          entry.cancelled = true;
          entry.stream?.cancel().catch(() => {});
          pending.delete(message.id);
        }
        return;
      }
      if (message.type !== "nxa-web-fetch") return;
      const id = message.id;
      const path = typeof message.path === "string" ? message.path : "";
      if (starting && ["/health", "/config", "/projects"].includes(path)) stage = `Web ${path}`;
      if (!path.startsWith("/") || path.length > 2048 || path.includes("\r") || path.includes("\n")) {
        postToFrame({ type: "nxa-web-error", id, message: "invalid guest Web path" });
        return;
      }
      const method = typeof message.method === "string" ? message.method.toUpperCase() : "GET";
      const headers = {};
      for (const [name, value] of Object.entries(message.headers || {})) headers[name] = String(value);
      let body = new Uint8Array(0);
      if (message.body) {
        try {
          body = message.body instanceof Uint8Array
            ? message.body
            : message.body instanceof ArrayBuffer
              ? new Uint8Array(message.body)
              : new Uint8Array(message.body);
        } catch {
          postToFrame({ type: "nxa-web-error", id, message: "invalid guest Web body" });
          return;
        }
      }
      const entry = { stream: null, cancelled: false };
      pending.set(id, entry);
      (async () => {
        try {
          const stream = await client.openStream({ method, path, headers, body });
          if (disposed || entry.cancelled) {
            await stream.cancel();
            return;
          }
          entry.stream = stream;
          postToFrame({ type: "nxa-web-response", id, status: stream.status, headers: stream.headers });
          for (;;) {
            if (entry.cancelled) break;
            const chunk = await stream.read();
            if (chunk === null) break;
            if (entry.cancelled) break;
            const copy = chunk.slice();
            postToFrame({ type: "nxa-web-chunk", id, data: copy });
          }
          if (!entry.cancelled) postToFrame({ type: "nxa-web-end", id });
        } catch (error) {
          if (disposed || entry.cancelled) return;
          postToFrame({
            type: "nxa-web-error",
            id,
            message: error instanceof Error ? error.message : String(error),
          });
        } finally {
          pending.delete(id);
        }
      })();
    };
    bindFrame.current = (frame) => {
      if (disposed || channel) return;
      const doc = frame.contentDocument;
      if (!doc || doc.location.origin !== window.location.origin || doc.location.pathname !== "/nxa-web/index.html") {
        stage = "Web frame";
        return failStartup();
      }
      const source = doc.defaultView;
      if (!source?.nxaWebPort) {
        stage = "Web transport";
        return failStartup();
      }
      channel = source.nxaWebPort;
      delete source.nxaWebPort;
      stage = "Web client";
      channel.onmessage = onMessage;
      unbindPreviewLinks = bindWorkspacePreviewLinks(
        doc, client.config?.allowedPorts, (target) => openPreviewRef.current(target),
      );
    };
    // A guest boot marker alone does not guarantee the HTTP channel is responding.
    client.request({ method: "GET", path: "/health" }, { timeoutMs: 15000 }).then((response) => {
      if (disposed || !starting) return;
      if (response.status !== 200) {
        stage = `VM /health · HTTP ${response.status}`;
        return failStartup();
      }
      stage = "Web bridge";
      clearTimeout(timer);
      timer = setTimeout(failStartup, 15000);
      setListening(true);
    }).catch(failStartup);
    return () => {
      disposed = true;
      clearTimeout(timer);
      bindFrame.current = null;
      unbindPreviewLinks?.();
      channel?.close();
      for (const entry of pending.values()) entry.stream?.cancel().catch(() => {});
      pending.clear();
    };
  }, [client, onFailure]);

  if (!listening) {
    return <PanelLoader web>{t("demo.webLoading")}</PanelLoader>;
  }
  return (
    <div className="vm-web-shell">
      <iframe
        onLoad={(event) => {
          const frame = event.currentTarget;
          const welcome = frame.contentDocument?.getElementById("welcome");
          const composer = frame.contentDocument?.getElementById("message");
          setPromptTargets(welcome && composer ? { welcome, composer } : null);
          frame.contentWindow.nxaConfirm = (message) => ask({ kind: "web", message });
          frameGuard.current?.();
          frameGuard.current = guardEmbeddedView(frame);
          bindFrame.current?.(frame);
        }}
        className="vm-web-frame"
        src="/nxa-web/index.html?bridge=2&defaultTheme=matrix"
        title={t("demo.webTitle", "nxa Web · trusted demo shell")}
        aria-label={t("demo.webAria", "nxa Web client running against the guest server")}
      />
      {connected && promptTargets && createPortal(
        <DemoPrompts t={t} composer={promptTargets.composer} />,
        promptTargets.welcome,
      )}
      {!connected && <PanelLoader web>{t("demo.webLoading")}</PanelLoader>}
    </div>
  );
}

export default function WebVmWorkspace({ appearance, onSite, onVisualsActive }) {
  const { t } = useI18n();
  const { layout = {}, text = {} } = appearance ?? {};
  const hidden = layout.hide ?? [];
  const notice = (
    <p className="section-notice" data-nxa-region="workspace.notice" role="note" hidden={hidden.includes("workspace.notice")}>
      {text["workspace.notice"] ?? t("demo.corsNotice", "Note: Model requests go directly to your provider. Its API must allow browser requests (CORS).")}
    </p>
  );
  const { ask, dialog } = useVmDialog(t);
  const workspaceRef = useRef(null);
  const panelsRef = useRef(null);
  const [bootKey, setBootKey] = useState(0);
  const [client, setClient] = useState(null);
  const [readyInfo, setReadyInfo] = useState(null);
  const [status, setStatus] = useState({ state: "loading", message: "" });
  const [checkpoint, setCheckpoint] = useState(null);
  const [saveMessage, setSaveMessage] = useState("");
  const [saving, setSaving] = useState(false);
  const [resetting, setResetting] = useState(false);
  const [view, setView] = useState("web");
  const [filesDirty, setFilesDirty] = useState(false);
  const [filesDiscardKey, setFilesDiscardKey] = useState(0);
  const [workspaceRevision, setWorkspaceRevision] = useState(0);
  const [previewTarget, setPreviewTarget] = useState(null);
  const notifyWorkspaceChange = useCallback(() => {
    setWorkspaceRevision((value) => value + 1);
  }, []);
  const [fullscreenMode, setFullscreenMode] = useState(null);
  const fullscreen = fullscreenMode !== null;
  const panelRefs = useRef({});
  const translateRef = useRef(t);
  useEffect(() => {
    translateRef.current = t;
  }, [t]);

  useEffect(() => {
    let cancelled = false;
    let vm = null;
    setStatus({ state: "loading", message: "" });
    setClient(null);
    setReadyInfo(null);
    setCheckpoint(null);
    setSaveMessage("");
    (async () => {
      let config;
      try {
        const response = await fetch("/webvm/config.json", { cache: "no-store" });
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        config = await response.json();
      } catch {
        if (!cancelled) setStatus({ state: "unavailable", message: "" });
        return;
      }
      try {
        if (!cancelled) setStatus({ state: "starting", message: "" });
        vm = await createGuestVmClient({
          config,
          workerUrl: "/webvm/lib/vm/worker.js",
          onStatus: (entry) => {
            if (cancelled) return;
            if (entry.state === "ready") {
              setReadyInfo(entry);
              setStatus({ state: "ready", message: "" });
            } else if (entry.state === "error") {
              setStatus({ state: "error", message: entry.message || "" });
            } else {
              setStatus({ state: entry.state, message: "" });
            }
            if (entry.checkpoint) setCheckpoint(entry.checkpoint);
          },
          onCheckpoint: (entry) => {
            if (cancelled) return;
            if (entry.state === "saved" && entry.generationId) {
              setCheckpoint((current) => ({
                ...(current || {}),
                pointer: { current: entry.generationId, previous: current?.pointer?.previous ?? null },
                state: current?.state || "saved",
              }));
              if (entry.automatic) setSaveMessage(translateRef.current("demo.saved", "Saved"));
            } else if (entry.state === "error") {
              setSaveMessage(entry.message || translateRef.current("demo.saveFailed", "Save failed"));
            }
          },
        });
        if (cancelled) {
          vm.close();
          return;
        }
        setClient(vm);
        const info = await vm.waitReady(120000);
        if (cancelled) return;
        setReadyInfo(info);
        setStatus({ state: "ready", message: "" });
        if (info.checkpoint) setCheckpoint(info.checkpoint);
        try {
          const current = await vm.checkpointStatus();
          if (!cancelled) setCheckpoint(current);
        } catch {}
      } catch (error) {
        if (!cancelled) {
          setStatus({ state: "error", message: error instanceof Error ? error.message : String(error) });
        }
      }
    })();
    return () => {
      cancelled = true;
      if (vm) {
        try { vm.close(); } catch {}
      }
    };
  }, [bootKey]);

  useEffect(() => containWheel(panelsRef.current), []);

  useEffect(() => {
    const onFullscreen = () => {
      if (document.fullscreenElement === workspaceRef.current) setFullscreenMode("native");
      else setFullscreenMode((mode) => mode === "native" ? null : mode);
    };
    document.addEventListener("fullscreenchange", onFullscreen);
    return () => document.removeEventListener("fullscreenchange", onFullscreen);
  }, []);

  useEffect(() => {
    if (fullscreenMode !== "page") return;
    const workspace = workspaceRef.current;
    const viewport = window.visualViewport;
    const fitViewport = () => {
      workspace.style.setProperty("--vm-top", `${viewport?.offsetTop ?? 0}px`);
      workspace.style.setProperty("--vm-height", `${viewport?.height ?? window.innerHeight}px`);
    };
    const onKeyDown = (event) => {
      if (event.key === "Escape") setFullscreenMode(null);
    };
    document.documentElement.classList.add("vm-page-fullscreen");
    fitViewport();
    viewport?.addEventListener("resize", fitViewport);
    viewport?.addEventListener("scroll", fitViewport);
    window.addEventListener("resize", fitViewport);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.documentElement.classList.remove("vm-page-fullscreen");
      workspace.style.removeProperty("--vm-top");
      workspace.style.removeProperty("--vm-height");
      viewport?.removeEventListener("resize", fitViewport);
      viewport?.removeEventListener("scroll", fitViewport);
      window.removeEventListener("resize", fitViewport);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [fullscreenMode]);

  const toggleFullscreen = async () => {
    const workspace = workspaceRef.current;
    if (fullscreenMode === "page") {
      setFullscreenMode(null);
      return;
    }
    if (document.fullscreenElement === workspace) {
      await document.exitFullscreen();
      return;
    }
    // Mobile browsers can leave native fullscreen when an input receives focus.
    if (navigator.maxTouchPoints > 0 || !document.fullscreenEnabled || !workspace.requestFullscreen) {
      setFullscreenMode("page");
      return;
    }
    try {
      await workspace.requestFullscreen();
    } catch {
      setFullscreenMode("page");
    }
  };

  const save = useCallback(async () => {
    if (!client || !readyInfo || saving) return;
    setSaving(true);
    setSaveMessage(t("demo.saving", "Saving…"));
    try {
      const result = await client.saveCheckpoint({ automatic: false });
      if (result?.ok) {
        const kb = Math.round((result.copyBytes || result.stateBytes || 0) / 1024);
        setSaveMessage(`${t("demo.saved", "Saved")} · ${kb} KiB · ${result.pausedMs ?? 0} ms`);
      } else {
        setSaveMessage(result?.message || t("demo.saveFailed", "Save failed"));
      }
      try { setCheckpoint(await client.checkpointStatus()); } catch {}
    } catch (error) {
      setSaveMessage(error instanceof Error ? error.message : t("demo.saveFailed", "Save failed"));
    } finally {
      setSaving(false);
    }
  }, [client, readyInfo, saving, t]);

  const reset = useCallback(async () => {
    if (!client || resetting) return;
    if (!await ask({ kind: "reset", message: t("demo.resetConfirm") })) return;
    setResetting(true);
    try {
      await client.reset();
      setClient(null);
      setReadyInfo(null);
      setPreviewTarget(null);
      setBootKey((value) => value + 1);
    } catch (error) {
      setStatus({ state: "error", message: error instanceof Error ? error.message : String(error) });
    } finally {
      setResetting(false);
    }
  }, [ask, client, resetting, t]);

  const selectView = async (id, targetPreview = null) => {
    if (view === "files" && id !== "files" && filesDirty) {
      if (!await ask({ kind: "discard", message: t("demo.filesDiscard") })) return;
      setFilesDirty(false);
      setFilesDiscardKey((value) => value + 1);
    }
    if (targetPreview) setPreviewTarget(targetPreview);
    setView(id);
    requestAnimationFrame(() => {
      const panel = panelRefs.current[id];
      if (!panel) return;
      let target = panel;
      if (id === "terminal" || id === "shell") {
        target = panel.querySelector("textarea.xterm-helper-textarea") ?? panel;
      } else if (id === "web") {
        target = panel.querySelector("iframe.vm-web-frame") ?? panel;
      } else if (id === "browser") {
        target = panel.querySelector("iframe.vm-browser-frame")
          ?? panel.querySelector(".vm-browser-bar input")
          ?? panel;
      } else if (id === "files") {
        target = panel.querySelector(".vm-files-explorer:not([hidden]) .vm-file-row")
          ?? panel.querySelector(".vm-files-bar button:enabled") ?? panel;
      }
      target.focus({ preventScroll: true });
    });
  };

  const configured = status.state !== "unavailable";
  const ready = Boolean(readyInfo && client);
  const writable = checkpoint?.writable !== false;
  const saveLabel = saving ? t("demo.saving", "Saving…") : t("demo.save", "Save");
  const checkpointNotice = checkpoint?.state === "disabled"
    ? t("demo.saveRequiresHttps")
    : checkpoint?.state === "locked"
      ? t("demo.locked", "Another tab owns this workspace checkpoint.")
      : checkpoint?.writable === false
        ? checkpoint.error || t("demo.locked", "Another tab owns this workspace checkpoint.")
        : "";
  const saveStatus = writable ? saveMessage : checkpointNotice;
  const visibleCheckpointNotice = ready ? checkpointNotice : "";
  const resetLabel = t("demo.reset", "Reset");
  const fullscreenLabel = fullscreen ? t("demo.exitFullscreen", "Exit fullscreen") : t("demo.fullscreen", "Fullscreen");

  return (
    <section id="demo" className="workspace-wrap section" data-nxa-region="workspace" aria-labelledby="demo-title">
      <div className="section-head">
        <p className="kicker">{t("demo.kicker", "01 / try it now")}</p>
        <h2 id="demo-title" data-nxa-region="workspace.title">
          {text["workspace.title"] ?? t("demo.title", "Run nxa in your browser.")}
        </h2>
        <p className="section-intro" data-nxa-region="workspace.intro" hidden={hidden.includes("workspace.intro")}>
          {text["workspace.intro"] ?? t("demo.lede", "A real 32-bit Linux guest boots locally in this tab. Edit files in the terminal or shell; nothing runs on a server.")}
        </p>
      </div>
      {layout.notice === "above" ? notice : null}
      {text["workspace.before"] && <p className="site-workspace-caption" data-nxa-region="workspace.before">{text["workspace.before"]}</p>}
      <div className="workspace-trim" aria-hidden="true" />
      <div
        ref={workspaceRef}
        data-nxa-region="workspace.frame"
        className={`vm-workspace${configured ? "" : " is-unavailable"}${fullscreenMode === "page" ? " is-page-fullscreen" : ""}`}
        role="region"
        aria-label={t("demo.workspaceAria", "Interactive nxa browser demo")}
        aria-describedby="vm-keyboard-hint"
      >
        {dialog}
        <div className="vm-head" data-nxa-region="workspace.toolbar">
          <span className="vm-status" data-state={status.state} role="status" aria-live="polite">
            <span>{statusText(status.state, status, t)}</span>
          </span>
          <span className="vm-title">nxa / WebVM</span>
          <div className="vm-tabs" hidden={!configured} role="tablist" aria-label={t("demo.viewsAria", "Demo views")}>
            {VIEWS.map((item) => (
              <button
                key={item.id}
                type="button"
                role="tab"
                id={`demo-tab-${item.id}`}
                aria-controls={`demo-panel-${item.id}`}
                aria-selected={view === item.id}
                onClick={() => selectView(item.id)}
              >
                {t(item.labelKey, item.fallback)}
              </button>
            ))}
          </div>
          <div className="vm-head-actions" hidden={!configured}>
            <button type="button" onClick={save} disabled={!ready || saving || !writable} aria-label={saveLabel}
              title={saveStatus && !saving ? `${saveLabel} · ${saveStatus}` : saveLabel} aria-describedby="vm-save-status vm-checkpoint">
              <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="M5 3h11l5 5v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2ZM7 3v6h9V3M7 21v-8h10v8" />
              </svg>
            </button>
            <button type="button" onClick={reset} disabled={!client || resetting || !writable} aria-label={resetLabel} title={resetLabel}>
              <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="M3 4v6h6M3 10a9 9 0 1 1 1.2 7" />
              </svg>
            </button>
            <button type="button" onClick={toggleFullscreen} aria-pressed={fullscreen} aria-label={fullscreenLabel} title={fullscreenLabel}>
              <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d={fullscreen
                  ? "M9 3v6H3m12-6v6h6M3 15h6v6m6 0v-6h6"
                  : "M9 3H3v6m12-6h6v6M3 15v6h6m6 0h6v-6"} />
              </svg>
            </button>
          </div>
        </div>
        {visibleCheckpointNotice && <p className="vm-checkpoint-note" role="status">{visibleCheckpointNotice}</p>}
        <div ref={panelsRef} className="vm-tab-panels">
          {!configured ? (
            <div className="vm-panel">
              <div className="vm-notice">
                <div className="vm-downloads">
                  <a className="btn" href="https://github.com/immane/nxa/releases">{t("demo.download", "Install nxa locally")}</a>
                </div>
              </div>
            </div>
          ) : (
            VIEWS.map(({ id, channel }) => (
              <div key={id}
                ref={(element) => { panelRefs.current[id] = element; }}
                className="vm-panel"
                role="tabpanel"
                id={`demo-panel-${id}`}
                aria-labelledby={`demo-tab-${id}`}
                hidden={view !== id}
                tabIndex={-1}>
                {!ready && status.state === "error" ? (
                  <div className="vm-notice">{statusText(status.state, status, t)}</div>
                ) : !ready ? (
                  <PanelLoader web={id === "web"}>{statusText(status.state, status, t)}</PanelLoader>
                ) : id === "web" ? (
                  <WebPanel client={client} active={view === id} t={t} ask={ask}
                    onOpenPreview={(target) => selectView("browser", target)} />
                ) : id === "browser" ? (
                  <BrowserPanel client={client} active={view === id} t={t}
                    refreshKey={workspaceRevision} previewTarget={previewTarget}
                    appearance={appearance} onSite={onSite} onVisualsActive={onVisualsActive}
                    workspaceRef={workspaceRef} fullscreenMode={fullscreenMode} />
                ) : id === "files" ? (
                  <VmFilesPanel
                    ask={ask}
                    client={client}
                    active={view === id}
                    t={t}
                    onWorkspaceChange={notifyWorkspaceChange}
                    onDirtyChange={setFilesDirty}
                    discardKey={filesDiscardKey}
                  />
                ) : (
                  <TerminalPanel client={client} channel={channel} active={view === id} t={t}
                    restored={["restored", "recovered"].includes(readyInfo.checkpoint?.state)}
                    ariaLabel={id === "shell" ? t("demo.shellAria") : t("demo.terminalAria")} />
                )}
              </div>
            ))
          )}
        </div>
        <span id="vm-save-status" className="vm-sr" role="status">{saveStatus}</span>
        <span id="vm-keyboard-hint" hidden>{t("demo.keyboardHint")}</span>
        <span id="vm-checkpoint" hidden>
          {checkpoint?.pointer?.current && t("demo.savedAt").replace("{selection}", checkpoint.pointer.current)}
        </span>
      </div>
      {text["workspace.after"] && <p className="site-workspace-caption" data-nxa-region="workspace.after">{text["workspace.after"]}</p>}
      {layout.notice !== "above" ? notice : null}
    </section>
  );
}
