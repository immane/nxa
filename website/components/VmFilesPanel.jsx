"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { MAX_WORKSPACE_BYTES } from "../lib/vm/guest-channels.js";
import { renderMarkdown } from "../lib/markdown.js";
import VmCodeEditor from "./VmCodeEditor";
import {
  buildWorkspaceArchive,
  decodeTextFile,
  formatWorkspaceSize,
  normalizeWorkspacePath,
  parseWorkspaceArchive,
} from "../lib/vm/workspace-archive.js";

const MEDIA_TYPES = {
  png: { kind: "image", mime: "image/png" },
  jpg: { kind: "image", mime: "image/jpeg" },
  jpeg: { kind: "image", mime: "image/jpeg" },
  gif: { kind: "image", mime: "image/gif" },
  webp: { kind: "image", mime: "image/webp" },
  avif: { kind: "image", mime: "image/avif" },
  svg: { kind: "image", mime: "image/svg+xml" },
  mp3: { kind: "audio", mime: "audio/mpeg" },
  wav: { kind: "audio", mime: "audio/wav" },
  ogg: { kind: "audio", mime: "audio/ogg" },
  m4a: { kind: "audio", mime: "audio/mp4" },
  aac: { kind: "audio", mime: "audio/aac" },
  mp4: { kind: "video", mime: "video/mp4" },
  webm: { kind: "video", mime: "video/webm" },
  mov: { kind: "video", mime: "video/quicktime" },
};

const DEFAULT_SIDEBAR_WIDTH = 232;
const MIN_SIDEBAR_WIDTH = 160;
const MAX_SIDEBAR_WIDTH = 420;
const ICON_PATHS = {
  sidebar: "M4 4h16v16H4zM9 4v16",
  refresh: "M20 11a8 8 0 1 0-2.34 5.66M20 4v7h-7",
  newFile: "M13 3H6a1 1 0 0 0-1 1v16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V9zM13 3v6h6M12 12v6M9 15h6",
  newFolder: "M3 6a1 1 0 0 1 1-1h5l2 2h9a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1zM12 11v6M9 14h6",
  imp: "M12 16V4m-5 5 5-5 5 5M4 16v4h16v-4",
  download: "M12 4v12m-5-5 5 5 5-5M4 16v4h16v-4",
  revert: "M3 4v6h6M3 10a9 9 0 1 1 1.2 7",
  save: "M5 3h11l5 5v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2ZM7 3v6h9V3M7 21v-8h10v8",
  eye: "M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12zM12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z",
  edit: "M4 20h4l10.5-10.5a2.1 2.1 0 0 0-3-3L5 17v3zM13.5 6.5l3 3",
};

function ActionIcon({ name }) {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d={ICON_PATHS[name]} />
    </svg>
  );
}

function mediaTypeForPath(path) {
  const dot = path.lastIndexOf(".");
  if (dot < 0) return null;
  return MEDIA_TYPES[path.slice(dot + 1).toLowerCase()] ?? null;
}

function buildTree(entries) {
  const root = { name: "", path: "", type: "directory", children: [] };
  for (const entry of entries) {
    const parts = entry.path.split("/");
    let node = root;
    for (let index = 0; index < parts.length; index += 1) {
      const name = parts[index];
      const last = index === parts.length - 1;
      let child = node.children.find((candidate) => candidate.name === name);
      if (last) {
        if (!child) {
          child = { ...entry, name };
          if (entry.type === "directory") child.children = [];
          node.children.push(child);
        } else if (entry.type !== "directory") {
          Object.assign(child, entry, { name });
          delete child.children;
        }
      } else {
        if (!child) {
          child = { name, path: parts.slice(0, index + 1).join("/"), type: "directory", children: [] };
          node.children.push(child);
        } else if (!child.children) {
          child.children = [];
          child.type = "directory";
        }
        node = child;
      }
    }
  }
  function sort(node) {
    node.children.sort((a, b) => {
      if (a.type !== b.type && (a.type === "directory") !== (b.type === "directory")) {
        return a.type === "directory" ? -1 : 1;
      }
      return a.name.localeCompare(b.name);
    });
    for (const child of node.children) if (child.children) sort(child);
  }
  sort(root);
  return root.children;
}

function flattenTree(nodes, expanded, depth = 0, rows = []) {
  for (const node of nodes) {
    rows.push({ ...node, depth });
    if (node.type === "directory" && expanded.has(node.path)) {
      flattenTree(node.children, expanded, depth + 1, rows);
    }
  }
  return rows;
}

function fileFromEntry(entry) {
  return new Promise((resolve, reject) => entry.file(resolve, reject));
}

function readDirectoryEntries(reader) {
  return new Promise((resolve, reject) => reader.readEntries(resolve, reject));
}

async function walkEntry(entry, prefix, collected) {
  const path = prefix ? `${prefix}/${entry.name}` : entry.name;
  const normalized = normalizeWorkspacePath(path);
  if (!normalized) throw new Error("invalid drop path");
  if (entry.isFile) {
    collected.push({ path: normalized, file: await fileFromEntry(entry) });
  } else if (entry.isDirectory) {
    collected.push({ path: normalized, directory: true });
    const reader = entry.createReader();
    for (;;) {
      const batch = await readDirectoryEntries(reader);
      if (!batch.length) break;
      for (const child of batch) await walkEntry(child, normalized, collected);
    }
  }
}

async function readDrop(dataTransfer) {
  const items = Array.from(dataTransfer?.items ?? []);
  const entries = [];
  const fallback = [];
  for (const item of items) {
    if (item.kind !== "file") continue;
    // Must run synchronously while the drop event still owns the item.
    const entry = typeof item.webkitGetAsEntry === "function" ? item.webkitGetAsEntry() : null;
    if (entry) entries.push(entry);
    else {
      const file = item.getAsFile();
      if (file) fallback.push({ path: file.name, file });
    }
  }
  if (!entries.length) {
    const files = Array.from(dataTransfer?.files ?? []).map((file) => ({ path: file.name, file }));
    return files.length ? files : fallback;
  }
  const collected = [];
  for (const entry of entries) await walkEntry(entry, "", collected);
  return [...collected, ...fallback];
}

function isFileDrag(event) {
  return Array.from(event.dataTransfer?.types ?? []).includes("Files");
}

function downloadBytes(bytes, filename) {
  const url = URL.createObjectURL(new Blob([bytes], { type: "application/octet-stream" }));
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  link.style.display = "none";
  document.body.appendChild(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function FileIcon({ directory, open, link }) {
  if (directory) {
    return (
      <svg viewBox="0 0 16 16" aria-hidden="true">
        <path d={open
          ? "M1.8 4.2h4.4l1.3 1.5h6.7v7.9H1.8zM1.8 4.2V2.4h4.4l1.3 1.5"
          : "M1.8 3h4.4l1.3 1.5h6.7v8.2H1.8z"} />
      </svg>
    );
  }
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true">
      {link
        ? <path d="M6.4 9.6 9.6 6.4M5.3 7.2l-1.5 1.5a2 2 0 0 0 2.8 2.8l1.1-1.1M10.7 8.8l1.5-1.5a2 2 0 0 0-2.8-2.8L8.3 5.6" />
        : <path d="M3.2 1.8h6.2l3.4 3.4v9H3.2zM9.4 1.8v3.4h3.4" />}
    </svg>
  );
}

function MediaPreview({ entry, media, t }) {
  const [url, setUrl] = useState("");
  useEffect(() => {
    if (!entry?.data) {
      setUrl("");
      return undefined;
    }
    const next = URL.createObjectURL(new Blob([entry.data], { type: media.mime }));
    setUrl(next);
    return () => URL.revokeObjectURL(next);
  }, [entry, media]);

  if (!url) {
    return <div className="vm-files-preview-body"><p className="vm-files-hint">{t("demo.filesReading")}</p></div>;
  }
  if (media.kind === "image") {
    return (
      <div className="vm-files-preview-body vm-files-media">
        <img src={url} alt={entry.path} />
      </div>
    );
  }
  if (media.kind === "audio") {
    return (
      <div className="vm-files-preview-body vm-files-media">
        <audio controls src={url} />
      </div>
    );
  }
  return (
    <div className="vm-files-preview-body vm-files-media">
      <video controls src={url} />
    </div>
  );
}

export default function VmFilesPanel({ client, active, t, ask, onWorkspaceChange, onDirtyChange, discardKey = 0 }) {
  const [entries, setEntries] = useState([]);
  const [archive, setArchive] = useState(null);
  const [selected, setSelected] = useState("");
  const [expanded, setExpanded] = useState(() => new Set());
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [error, setError] = useState(null);
  const [notice, setNotice] = useState(null);
  const [draft, setDraft] = useState(null);
  const [markdownPreview, setMarkdownPreview] = useState(false);
  const [sidebarOpen, setSidebarOpen] = useState(() => (typeof window === "undefined" ? true : window.innerWidth > 760));
  const [sidebarWidth, setSidebarWidth] = useState(DEFAULT_SIDEBAR_WIDTH);
  const inputRef = useRef(null);
  const layoutRef = useRef(null);
  const resizeRef = useRef(null);
  const dragDepth = useRef(0);
  const wasActiveRef = useRef(false);
  const discardKeyRef = useRef(discardKey);

  function sidebarMaxWidth() {
    const width = layoutRef.current?.getBoundingClientRect().width ?? MAX_SIDEBAR_WIDTH + 280;
    return Math.max(MIN_SIDEBAR_WIDTH, Math.min(MAX_SIDEBAR_WIDTH, width - 260));
  }

  function clampSidebarWidth(value) {
    return Math.min(Math.max(value, MIN_SIDEBAR_WIDTH), sidebarMaxWidth());
  }

  function startResize(event) {
    if (event.button !== 0) return;
    event.preventDefault();
    resizeRef.current = { startX: event.clientX, startWidth: sidebarWidth };
    event.currentTarget.setPointerCapture?.(event.pointerId);
  }

  function moveResize(event) {
    if (!resizeRef.current) return;
    const delta = event.clientX - resizeRef.current.startX;
    setSidebarWidth(clampSidebarWidth(resizeRef.current.startWidth + delta));
  }

  function endResize(event) {
    if (!resizeRef.current) return;
    resizeRef.current = null;
    event.currentTarget.releasePointerCapture?.(event.pointerId);
  }

  useEffect(() => {
    if (!notice) return undefined;
    const timer = setTimeout(() => setNotice(null), 2600);
    return () => clearTimeout(timer);
  }, [notice]);

  const loadWorkspace = useCallback(async ({ initial = false } = {}) => {
    if (!client) return;
    if (initial) setLoading(true);
    setError(null);
    try {
      const nextArchive = await client.exportWorkspace(30000);
      const nextEntries = parseWorkspaceArchive(nextArchive);
      setArchive(nextArchive);
      setEntries(nextEntries);
      setDraft(null);
      setExpanded(new Set(nextEntries.filter((entry) => entry.type === "directory").map((entry) => entry.path)));
      setSelected((current) => {
        if (nextEntries.some((entry) => entry.path === current)) return current;
        return (nextEntries.find((entry) => entry.path === "site/index.html")
          ?? nextEntries.find((entry) => entry.type === "file"))?.path ?? "";
      });
    } catch (loadError) {
      setError({ key: "demo.filesReadError", detail: loadError instanceof Error ? loadError.message : String(loadError) });
    } finally {
      if (initial) setLoading(false);
    }
  }, [client]);

  const tree = useMemo(() => buildTree(entries), [entries]);
  const rows = useMemo(() => flattenTree(tree, expanded), [tree, expanded]);
  const selectedEntry = entries.find((entry) => entry.path === selected) ?? null;
  const media = useMemo(
    () => (selectedEntry?.type === "file" ? mediaTypeForPath(selectedEntry.path) : null),
    [selectedEntry],
  );
  const preview = useMemo(() => {
    if (!selectedEntry || selectedEntry.type !== "file" || media) return null;
    if (selectedEntry.size > 512 * 1024) return { large: true };
    const text = decodeTextFile(selectedEntry.data);
    return text === null ? { binary: true } : { text };
  }, [selectedEntry, media]);
  const hasUnsaved = preview?.text !== undefined && draft !== null && draft !== preview.text;
  const isMarkdown = selectedEntry?.type === "file" && /\.(md|markdown)$/i.test(selectedEntry.path);
  const markdownHtml = useMemo(
    () => (isMarkdown && markdownPreview && preview?.text !== undefined ? renderMarkdown(draft ?? preview.text) : ""),
    [isMarkdown, markdownPreview, preview, draft],
  );

  useEffect(() => {
    setMarkdownPreview(false);
  }, [selected]);

  useEffect(() => {
    onDirtyChange?.(hasUnsaved);
  }, [hasUnsaved, onDirtyChange]);

  useEffect(() => () => onDirtyChange?.(false), [onDirtyChange]);

  useEffect(() => {
    if (discardKeyRef.current === discardKey) return;
    discardKeyRef.current = discardKey;
    setDraft(null);
    setMarkdownPreview(false);
  }, [discardKey]);

  useEffect(() => {
    if (!active) {
      wasActiveRef.current = false;
      return;
    }
    if (wasActiveRef.current || busy) return;
    wasActiveRef.current = true;
    async function activate() {
      if (hasUnsaved && !await ask({ kind: "discard", message: t("demo.filesDiscard") })) return;
      setNotice(null);
      await loadWorkspace({ initial: entries.length === 0 });
    }
    void activate();
  }, [active, ask, busy, entries.length, hasUnsaved, loadWorkspace, t]);

  function confirmDiscard() {
    return !hasUnsaved || ask({ kind: "discard", message: t("demo.filesDiscard") });
  }

  function confirmOverwrite(count) {
    return ask({ kind: "overwrite", message: t("demo.filesOverwrite").replace("{count}", String(count)) });
  }

  function toggleDirectory(path) {
    setExpanded((current) => {
      const next = new Set(current);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }

  async function selectFile(path) {
    if (path !== selected) {
      if (!await confirmDiscard()) return;
      setDraft(null);
      setSelected(path);
    }
    if (typeof window !== "undefined" && window.innerWidth <= 760) setSidebarOpen(false);
  }

  async function saveDraft() {
    if (!selectedEntry || selectedEntry.type !== "file" || !hasUnsaved || busy || loading) return;
    const data = new TextEncoder().encode(draft ?? "");
    if (data.byteLength > MAX_WORKSPACE_BYTES) {
      setError({ key: "demo.filesTooLarge" });
      return;
    }
    setBusy(true);
    setError(null);
    setNotice({ key: "demo.saving" });
    try {
      const nextArchive = buildWorkspaceArchive([{ path: selectedEntry.path, data }]);
      await client.importWorkspace(nextArchive, 30000);
      await loadWorkspace();
      setNotice({ key: "demo.filesSaved" });
      onWorkspaceChange?.();
    } catch (saveError) {
      setNotice(null);
      setError({
        key: saveError instanceof Error && /too large/i.test(saveError.message) ? "demo.filesTooLarge" : "demo.saveFailed",
        detail: saveError instanceof Error ? saveError.message : String(saveError),
      });
    } finally {
      setBusy(false);
    }
  }

  async function createEntry(kind) {
    if (busy || loading || !await confirmDiscard()) return;
    const label = kind === "directory" ? t("demo.filesNewFolderPrompt") : t("demo.filesNewFilePrompt");
    const raw = await ask({ kind, message: label });
    if (raw === null) return;
    let value = raw.trim();
    if (value.startsWith("/workspace/")) value = value.slice("/workspace/".length);
    const path = normalizeWorkspacePath(value);
    if (!path) {
      setError({ key: "demo.filesInvalidPath" });
      return;
    }
    const existing = entries.find((entry) => entry.path === path);
    if (existing) {
      if (kind === "directory" || existing.type === "directory") {
        setError({ key: "demo.filesExists" });
        return;
      }
      if (!await confirmOverwrite(1)) return;
    }
    setBusy(true);
    setError(null);
    setNotice({ key: "demo.filesImporting" });
    try {
      const nextArchive = buildWorkspaceArchive([
        kind === "directory" ? { path, directory: true } : { path, data: new Uint8Array(0) },
      ]);
      await client.importWorkspace(nextArchive, 30000);
      await loadWorkspace();
      if (kind !== "directory") setSelected(path);
      setNotice({ key: "demo.filesImported", count: 1 });
      onWorkspaceChange?.();
    } catch (createError) {
      setNotice(null);
      setError({ key: "demo.filesImportFailed", detail: createError instanceof Error ? createError.message : String(createError) });
    } finally {
      setBusy(false);
    }
  }

  async function importFiles(items) {
    if (busy || loading || !items.length) return;
    if (!await confirmDiscard()) return;
    setError(null);
    setNotice(null);
    const prepared = [];
    let total = 0;
    try {
      for (const item of items) {
        const path = normalizeWorkspacePath(item.path);
        if (!path) throw new Error("invalid workspace path");
        if (item.directory) {
          prepared.push({ path, directory: true });
          continue;
        }
        const data = new Uint8Array(await item.file.arrayBuffer());
        total += data.byteLength;
        if (total > MAX_WORKSPACE_BYTES) {
          setError({ key: "demo.filesTooLarge" });
          return;
        }
        prepared.push({ path, data });
      }
      let nextArchive;
      try {
        nextArchive = buildWorkspaceArchive(prepared);
      } catch (buildError) {
        if (/too large/i.test(String(buildError?.message))) setError({ key: "demo.filesTooLarge" });
        else setError({ key: "demo.filesImportFailed", detail: buildError?.message });
        return;
      }
      const existingTypes = new Map(entries.map((entry) => [entry.path, entry.type]));
      const conflicts = prepared.filter((entry) => existingTypes.has(entry.path)
        && (entry.directory ? existingTypes.get(entry.path) !== "directory" : true));
      if (conflicts.length && !await confirmOverwrite(conflicts.length)) {
        return;
      }
      setBusy(true);
      setNotice({ key: "demo.filesImporting" });
      await client.importWorkspace(nextArchive, 30000);
      await loadWorkspace();
      setNotice({
        key: "demo.filesImported",
        count: prepared.filter((entry) => !entry.directory).length || prepared.length,
      });
      onWorkspaceChange?.();
    } catch (importError) {
      setNotice(null);
      setError({ key: "demo.filesImportFailed", detail: importError instanceof Error ? importError.message : String(importError) });
    } finally {
      setBusy(false);
    }
  }

  async function refreshWorkspace() {
    if (busy || loading || !await confirmDiscard()) return;
    setNotice(null);
    void loadWorkspace();
  }

  async function handleDrop(event) {
    if (!isFileDrag(event)) return;
    event.preventDefault();
    dragDepth.current = 0;
    setDragging(false);
    if (busy || loading) return;
    try {
      const dropped = await readDrop(event.dataTransfer);
      if (dropped.length) await importFiles(dropped);
      else setError({ key: "demo.filesReadError" });
    } catch (dropError) {
      setError({ key: "demo.filesImportFailed", detail: dropError instanceof Error ? dropError.message : String(dropError) });
    }
  }

  function handleInput(event) {
    const files = Array.from(event.target.files ?? []).map((file) => ({ path: file.name, file }));
    event.target.value = "";
    if (files.length) void importFiles(files);
  }

  const errorText = error ? `${t(error.key)}${error.detail ? `: ${error.detail}` : ""}` : "";
  const noticeText = notice ? t(notice.key).replace("{count}", String(notice.count ?? "")) : "";
  const selectedPath = selectedEntry ? selectedEntry.path : "";

  return (
    <div
      className={`vm-files-shell${dragging ? " is-dragging" : ""}`}
      onDragEnter={(event) => {
        if (!isFileDrag(event)) return;
        event.preventDefault();
        dragDepth.current += 1;
        setDragging(true);
      }}
      onDragOver={(event) => {
        if (!isFileDrag(event)) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = "copy";
      }}
      onDragLeave={(event) => {
        if (!isFileDrag(event) && dragDepth.current === 0) return;
        event.preventDefault();
        dragDepth.current = Math.max(0, dragDepth.current - 1);
        if (dragDepth.current === 0) setDragging(false);
      }}
      onDrop={(event) => { void handleDrop(event); }}
    >
      <div className="vm-files-bar">
        <button
          type="button"
          className="vm-files-icon-button"
          onClick={() => setSidebarOpen((open) => !open)}
          aria-label={t("demo.filesSidebar")}
          title={t("demo.filesSidebar")}
          aria-pressed={sidebarOpen}
        >
          <ActionIcon name="sidebar" />
        </button>
        <span className="vm-files-root">/workspace</span>
        <div className="vm-files-actions">
          <button
            type="button"
            className="vm-files-icon-button"
            onClick={refreshWorkspace}
            disabled={loading || busy}
            aria-label={t("demo.filesRefresh")}
            title={t("demo.filesRefresh")}
          >
            <ActionIcon name="refresh" />
          </button>
          <button
            type="button"
            className="vm-files-icon-button"
            onClick={() => void createEntry("file")}
            disabled={busy || loading}
            aria-label={t("demo.filesNewFile")}
            title={t("demo.filesNewFile")}
          >
            <ActionIcon name="newFile" />
          </button>
          <button
            type="button"
            className="vm-files-icon-button"
            onClick={() => void createEntry("directory")}
            disabled={busy || loading}
            aria-label={t("demo.filesNewFolder")}
            title={t("demo.filesNewFolder")}
          >
            <ActionIcon name="newFolder" />
          </button>
          <button
            type="button"
            className="vm-files-icon-button"
            onClick={() => inputRef.current?.click()}
            disabled={busy || loading}
            aria-label={t("demo.filesImport")}
            title={t("demo.filesImport")}
          >
            <ActionIcon name="imp" />
          </button>
          <button
            type="button"
            className="vm-files-icon-button"
            onClick={() => archive && downloadBytes(archive, "workspace.tar")}
            disabled={!archive || loading}
            aria-label={t("demo.filesDownload")}
            title={t("demo.filesDownload")}
          >
            <ActionIcon name="download" />
          </button>
        </div>
        <input ref={inputRef} type="file" multiple hidden onChange={handleInput} />
      </div>
      <div
        ref={layoutRef}
        className="vm-files-layout"
        style={{ "--vm-files-sidebar-width": `${sidebarWidth}px` }}
      >
        {(errorText || noticeText) && (
          <div className={`vm-files-toast${errorText ? " is-error" : ""}`} role={errorText ? "alert" : "status"}>
            {errorText || noticeText}
          </div>
        )}
        {sidebarOpen && (
          <>
            <button
              type="button"
              className="vm-files-sidebar-backdrop"
              aria-label={t("demo.filesSidebar")}
              onClick={() => setSidebarOpen(false)}
            />
            <div className="vm-files-sidebar" role="tree" aria-label="/workspace">
              {loading && !rows.length ? (
                <p className="vm-files-empty">{t("demo.filesReading")}</p>
              ) : rows.length ? rows.map((row) => (
                <button
                  key={row.path}
                  type="button"
                  role="treeitem"
                  aria-level={row.depth + 1}
                  aria-expanded={row.type === "directory" ? expanded.has(row.path) : undefined}
                  aria-selected={selectedPath === row.path ? "true" : undefined}
                  className={`vm-file-row${selectedPath === row.path ? " is-selected" : ""}`}
                  style={{ paddingLeft: `${8 + row.depth * 14}px` }}
                  onClick={() => (row.type === "directory" ? toggleDirectory(row.path) : selectFile(row.path))}
                >
                  <span className="vm-file-caret" aria-hidden="true">
                    {row.type === "directory" ? (expanded.has(row.path) ? "▾" : "▸") : ""}
                  </span>
                  <span className="vm-file-icon"><FileIcon directory={row.type === "directory"} open={expanded.has(row.path)} link={row.type === "symlink"} /></span>
                  <span className="vm-file-name">{row.name}</span>
                  {row.type !== "directory" && <span className="vm-file-size">{formatWorkspaceSize(row.size)}</span>}
                </button>
              )) : (
                <p className="vm-files-empty">{t("demo.filesEmpty")}</p>
              )}
            </div>
            <div
              className="vm-files-splitter"
              role="separator"
              aria-orientation="vertical"
              aria-label={t("demo.filesSidebar")}
              aria-valuemin={MIN_SIDEBAR_WIDTH}
              aria-valuemax={sidebarMaxWidth()}
              aria-valuenow={Math.round(sidebarWidth)}
              tabIndex={0}
              onPointerDown={startResize}
              onPointerMove={moveResize}
              onPointerUp={endResize}
              onPointerCancel={endResize}
              onDoubleClick={() => setSidebarWidth(DEFAULT_SIDEBAR_WIDTH)}
              onKeyDown={(event) => {
                const step = event.shiftKey ? 40 : 16;
                if (event.key === "ArrowLeft") {
                  event.preventDefault();
                  setSidebarWidth((value) => clampSidebarWidth(value - step));
                } else if (event.key === "ArrowRight") {
                  event.preventDefault();
                  setSidebarWidth((value) => clampSidebarWidth(value + step));
                } else if (event.key === "Home") {
                  event.preventDefault();
                  setSidebarWidth(MIN_SIDEBAR_WIDTH);
                } else if (event.key === "End") {
                  event.preventDefault();
                  setSidebarWidth(sidebarMaxWidth());
                }
              }}
            />
          </>
        )}
        <div className="vm-files-preview">
          {selectedEntry ? (
            <>
              <div className="vm-files-preview-head">
                <span title={`/workspace/${selectedEntry.path}`}>{selectedEntry.path}</span>
                <div className="vm-files-preview-actions">
                  {hasUnsaved && <span className="vm-files-unsaved">{t("demo.filesUnsaved")}</span>}
                  {isMarkdown && preview?.text !== undefined && (
                    <button
                      type="button"
                      className="vm-files-icon-button"
                      onClick={() => setMarkdownPreview((value) => !value)}
                      aria-label={markdownPreview ? t("demo.filesMarkdownEdit") : t("demo.filesMarkdownPreview")}
                      title={markdownPreview ? t("demo.filesMarkdownEdit") : t("demo.filesMarkdownPreview")}
                      aria-pressed={markdownPreview}
                    >
                      <ActionIcon name={markdownPreview ? "edit" : "eye"} />
                    </button>
                  )}
                  {preview?.text !== undefined && (
                    <>
                      <button
                        type="button"
                        className="vm-files-icon-button"
                        onClick={() => setDraft(null)}
                        disabled={!hasUnsaved || busy}
                        aria-label={t("demo.filesRevert")}
                        title={t("demo.filesRevert")}
                      >
                        <ActionIcon name="revert" />
                      </button>
                      <button
                        type="button"
                        className="vm-files-icon-button"
                        onClick={() => void saveDraft()}
                        disabled={!hasUnsaved || busy}
                        aria-label={t("demo.save")}
                        title={t("demo.save")}
                      >
                        <ActionIcon name="save" />
                      </button>
                    </>
                  )}
                  {selectedEntry.type === "file" && (
                    <button
                      type="button"
                      className="vm-files-icon-button"
                      onClick={() => downloadBytes(selectedEntry.data, selectedEntry.path.split("/").pop())}
                      aria-label={t("demo.filesDownloadFile")}
                      title={t("demo.filesDownloadFile")}
                    >
                      <ActionIcon name="download" />
                    </button>
                  )}
                </div>
              </div>
              {selectedEntry.type === "symlink" ? (
                <div className="vm-files-preview-body"><p className="vm-files-hint">{selectedEntry.target}</p></div>
              ) : media ? (
                <MediaPreview entry={selectedEntry} media={media} t={t} />
              ) : preview?.text !== undefined ? (
                isMarkdown && markdownPreview ? (
                  <div
                    className="vm-files-preview-body vm-files-markdown"
                    dangerouslySetInnerHTML={{ __html: markdownHtml }}
                  />
                ) : (
                  <div className="vm-files-preview-body vm-files-editor-wrap">
                    <VmCodeEditor
                      key={selectedEntry.path}
                      value={draft ?? preview.text}
                      filename={selectedEntry.path}
                      onChange={(nextValue) => setDraft(nextValue)}
                      onSave={() => {
                        if (hasUnsaved) void saveDraft();
                      }}
                      disabled={busy}
                    />
                  </div>
                )
              ) : preview?.large ? (
                <div className="vm-files-preview-body"><p className="vm-files-hint">{t("demo.filesPreviewTooLarge")}</p></div>
              ) : preview?.binary ? (
                <div className="vm-files-preview-body"><p className="vm-files-hint">{t("demo.filesBinary")}</p></div>
              ) : (
                <div className="vm-files-preview-body"><p className="vm-files-hint">{formatWorkspaceSize(selectedEntry.size)}</p></div>
              )}
            </>
          ) : (
            <div className="vm-files-preview-body"><p className="vm-files-hint">{t("demo.filesSelect")}</p></div>
          )}
        </div>
      </div>
      {dragging && <div className="vm-files-drop" aria-hidden="true">{t("demo.filesDrop")}</div>}
    </div>
  );
}
