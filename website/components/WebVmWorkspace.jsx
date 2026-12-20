"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { createGuestVmClient } from "../lib/vm/client.js";
import { useI18n } from "./I18n";

const VIEWS = [
  { id: "terminal", labelKey: "demo.terminal", fallback: "Terminal", channel: 1 },
  { id: "web", labelKey: "demo.web", fallback: "Web" },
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

function TerminalPanel({ client, ready, channel, active, ariaLabel, t }) {
  const containerRef = useRef(null);
  const termRef = useRef(null);
  const fitRef = useRef(null);
  const ptyRef = useRef(null);
  const [error, setError] = useState("");

  useEffect(() => {
    if (!client || !ready) return undefined;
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
        term = new Terminal({
          cursorBlink: true,
          convertEol: false,
          scrollback: 2000,
          fontFamily: "var(--mono)",
          fontSize: 13,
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
        if (pty.text) term.write(pty.text);
        pty.onOutput = (text) => term?.write(text);
        term.onData((data) => {
          pty.send(data).catch((sendError) => {
            if (!cancelled) setError(sendError instanceof Error ? sendError.message : String(sendError));
          });
        });
        observer = new ResizeObserver(() => {
          if (!containerRef.current || !termRef.current || !fitRef.current) return;
          try {
            fitRef.current.fit();
            ptyRef.current?.resize(termRef.current.rows, termRef.current.cols).catch(() => {});
          } catch {}
        });
        observer.observe(containerRef.current);
        pty.resize(term.rows, term.cols).catch(() => {});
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
  }, [client, ready, channel]);

  useEffect(() => {
    if (!active || !fitRef.current) return;
    const timer = setTimeout(() => {
      try {
        fitRef.current?.fit();
        const term = termRef.current;
        if (term && ptyRef.current) ptyRef.current.resize(term.rows, term.cols).catch(() => {});
      } catch {}
    }, 40);
    return () => clearTimeout(timer);
  }, [active]);

  return (
    <>
      <div ref={containerRef} className="vm-terminal" role="application" aria-label={ariaLabel} />
      {error ? <div className="vm-notice" role="alert">{error}</div> : null}
    </>
  );
}

function WebPanel({ client, ready, active, t }) {
  const iframeRef = useRef(null);
  const streamsRef = useRef(new Map());
  const [listening, setListening] = useState(false);

  useEffect(() => {
    if (!client || !ready) return undefined;
    const pending = streamsRef.current;
    const postToFrame = (message) => {
      const target = iframeRef.current?.contentWindow;
      if (target) target.postMessage(message, window.location.origin);
    };
    const onMessage = (event) => {
      if (event.origin !== window.location.origin) return;
      if (!iframeRef.current || event.source !== iframeRef.current.contentWindow) return;
      const message = event.data;
      if (!message || typeof message !== "object") return;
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
      (async () => {
        try {
          const stream = await client.openStream({ method, path, headers, body });
          const entry = { stream, cancelled: false };
          pending.set(id, entry);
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
    window.addEventListener("message", onMessage);
    setListening(true);
    return () => {
      window.removeEventListener("message", onMessage);
      for (const entry of pending.values()) entry.stream?.cancel().catch(() => {});
      pending.clear();
      setListening(false);
    };
  }, [client, ready]);

  if (!ready || !listening) {
    return <div className="vm-notice">{t("demo.webLoading", "Connecting trusted nxa Web client…")}</div>;
  }
  return (
    <iframe
      ref={iframeRef}
      className="vm-web-frame"
      src="/nxa-web/index.html"
      title={t("demo.webTitle", "nxa Web · trusted demo shell")}
      aria-label={t("demo.webAria", "nxa Web client running against the guest server")}
    />
  );
}

export default function WebVmWorkspace() {
  const { t } = useI18n();
  const workspaceRef = useRef(null);
  const [bootKey, setBootKey] = useState(0);
  const [client, setClient] = useState(null);
  const [readyInfo, setReadyInfo] = useState(null);
  const [status, setStatus] = useState({ state: "loading", message: "" });
  const [checkpoint, setCheckpoint] = useState(null);
  const [saveMessage, setSaveMessage] = useState("");
  const [saving, setSaving] = useState(false);
  const [resetting, setResetting] = useState(false);
  const [view, setView] = useState("terminal");
  const [fullscreen, setFullscreen] = useState(false);
  const tabRefs = useRef({});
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

  useEffect(() => {
    const onFullscreen = () => setFullscreen(document.fullscreenElement === workspaceRef.current);
    document.addEventListener("fullscreenchange", onFullscreen);
    return () => document.removeEventListener("fullscreenchange", onFullscreen);
  }, []);

  const toggleFullscreen = useCallback(async () => {
    try {
      if (document.fullscreenElement === workspaceRef.current) await document.exitFullscreen();
      else await workspaceRef.current?.requestFullscreen?.();
    } catch {}
  }, []);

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
    if (!window.confirm(t("demo.resetConfirm", "Reset this browser demo and delete its local checkpoint?"))) return;
    setResetting(true);
    try {
      await client.reset();
      setClient(null);
      setReadyInfo(null);
      setBootKey((value) => value + 1);
    } catch (error) {
      setStatus({ state: "error", message: error instanceof Error ? error.message : String(error) });
    } finally {
      setResetting(false);
    }
  }, [client, resetting, t]);

  const onTabKeyDown = (event, index) => {
    const keys = { ArrowRight: 1, ArrowLeft: -1, Home: -index, End: VIEWS.length - 1 - index };
    if (!(event.key in keys)) return;
    event.preventDefault();
    const next = VIEWS[(index + keys[event.key] + VIEWS.length) % VIEWS.length];
    setView(next.id);
    tabRefs.current[next.id]?.focus();
  };

  const configured = status.state !== "unavailable";
  const ready = Boolean(readyInfo && client);
  const writable = checkpoint?.writable !== false;

  return (
    <section id="demo" className="workspace-wrap" aria-labelledby="demo-title">
      <div className="section-head" style={{ marginBottom: "18px" }}>
        <p className="kicker">{t("demo.kicker", "00 / try it now")}</p>
        <h2 id="demo-title" className="!text-[clamp(24px,3vw,36px)]">{t("demo.title", "Run nxa in your browser.")}</h2>
        <p className="section-intro">{t("demo.lede", "A real 32-bit Linux guest boots locally in this tab. Edit files in the terminal or shell; nothing runs on a server.")}</p>
      </div>
      <div
        ref={workspaceRef}
        className="vm-workspace"
        role="region"
        aria-label={t("demo.workspaceAria", "Interactive nxa browser demo")}
      >
        <div className="vm-head">
          <span className="vm-title">{t("demo.title", "Run nxa in your browser.")}</span>
          <span className="vm-status" data-state={status.state} role="status" aria-live="polite">
            {statusText(status.state, status, t)}
          </span>
          <div className="vm-head-actions">
            <button type="button" onClick={save} disabled={!ready || saving || !writable}>
              {saving ? t("demo.saving", "Saving…") : t("demo.save", "Save")}
            </button>
            <button type="button" onClick={reset} disabled={!client || resetting || !writable}>
              {t("demo.reset", "Reset")}
            </button>
            <button type="button" onClick={toggleFullscreen} aria-pressed={fullscreen}>
              {fullscreen ? t("demo.exitFullscreen", "Exit fullscreen") : t("demo.fullscreen", "Fullscreen")}
            </button>
          </div>
        </div>
        <div className="vm-tabs" role="tablist" aria-label={t("demo.viewsAria", "Demo views")}>
          {VIEWS.map((item, index) => (
            <button
              key={item.id}
              ref={(element) => { tabRefs.current[item.id] = element; }}
              type="button"
              role="tab"
              id={`demo-tab-${item.id}`}
              aria-controls={`demo-panel-${item.id}`}
              aria-selected={view === item.id}
              tabIndex={view === item.id ? 0 : -1}
              onClick={() => setView(item.id)}
              onKeyDown={(event) => onTabKeyDown(event, index)}
            >
              {t(item.labelKey, item.fallback)}
            </button>
          ))}
        </div>
        <div className="vm-tab-panels">
          {!configured ? (
            <div className="vm-panel" role="tabpanel" id="demo-panel-terminal" aria-labelledby="demo-tab-terminal">
              <div className="vm-notice">
                <p>{t("demo.unavailable", "WebVM assets are not published on this preview.")}</p>
                <div className="vm-downloads">
                  <a className="btn" href="https://github.com/immane/nxa/releases">{t("demo.download", "Install nxa locally")}</a>
                </div>
              </div>
            </div>
          ) : (
            <>
              <div className="vm-panel" role="tabpanel" id="demo-panel-terminal" aria-labelledby="demo-tab-terminal" hidden={view !== "terminal"}>
                {ready ? (
                  <TerminalPanel client={client} ready={ready} channel={1} active={view === "terminal"} ariaLabel={t("demo.terminalAria", "nxa TUI terminal")} t={t} />
                ) : (
                  <div className="vm-notice">{statusText(status.state, status, t)}</div>
                )}
              </div>
              <div className="vm-panel" role="tabpanel" id="demo-panel-web" aria-labelledby="demo-tab-web" hidden={view !== "web"}>
                <WebPanel client={client} ready={ready} active={view === "web"} t={t} />
              </div>
              <div className="vm-panel" role="tabpanel" id="demo-panel-shell" aria-labelledby="demo-tab-shell" hidden={view !== "shell"}>
                {ready ? (
                  <TerminalPanel client={client} ready={ready} channel={2} active={view === "shell"} ariaLabel={t("demo.shellAria", "guest shell terminal")} t={t} />
                ) : (
                  <div className="vm-notice">{statusText(status.state, status, t)}</div>
                )}
              </div>
            </>
          )}
        </div>
        <p className="vm-hint">
          {t("demo.keyboardHint", "Click a terminal to focus. Tab cycles controls; Escape leaves fullscreen.")}
          {saveMessage ? ` · ${saveMessage}` : ""}
          {checkpoint?.pointer?.current ? ` · ${t("demo.savedAt", "Checkpoint {selection}").replace("{selection}", checkpoint.pointer.current)}` : ""}
          {checkpoint?.writable === false ? ` · ${t("demo.locked", "Another tab owns this workspace checkpoint.")}` : ""}
        </p>
      </div>
    </section>
  );
}
