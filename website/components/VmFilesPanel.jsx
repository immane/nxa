"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { MAX_WORKSPACE_BYTES } from "../lib/vm/guest-channels.js";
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

export default function VmFilesPanel({ client, active, t, onWorkspaceChange }) {
  const [activated, setActivated] = useState(active);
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
  const inputRef = useRef(null);
  const dragDepth = useRef(0);

  useEffect(() => {
    if (active) setActivated(true);
  }, [active]);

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

  useEffect(() => {
    if (activated) void loadWorkspace({ initial: true });
  }, [activated, loadWorkspace]);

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

  function confirmDiscard() {
    return !hasUnsaved || window.confirm(t("demo.filesDiscard"));
  }

  function toggleDirectory(path) {
    setExpanded((current) => {
      const next = new Set(current);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }

  function selectFile(path) {
    if (path === selected) return;
    if (!confirmDiscard()) return;
    setDraft(null);
    setSelected(path);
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
    if (busy || loading || !confirmDiscard()) return;
    const label = kind === "directory" ? t("demo.filesNewFolderPrompt") : t("demo.filesNewFilePrompt");
    const raw = window.prompt(label, kind === "directory" ? "folder" : "file.txt");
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
      if (!window.confirm(t("demo.filesOverwrite").replace("{count}", "1"))) return;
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
    if (!confirmDiscard()) return;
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
      if (conflicts.length && !window.confirm(t("demo.filesOverwrite").replace("{count}", String(conflicts.length)))) {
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

  function refreshWorkspace() {
    if (busy || loading || !confirmDiscard()) return;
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
        <span className="vm-files-root">/workspace</span>
        <div className="vm-files-actions">
          <button
            type="button"
            onClick={refreshWorkspace}
            disabled={loading || busy}
            aria-label={t("demo.filesRefresh")}
            title={t("demo.filesRefresh")}
          >
            {t("demo.filesRefresh")}
          </button>
          <button
            type="button"
            onClick={() => void createEntry("file")}
            disabled={busy || loading}
            aria-label={t("demo.filesNewFile")}
            title={t("demo.filesNewFile")}
          >
            {t("demo.filesNewFile")}
          </button>
          <button
            type="button"
            onClick={() => void createEntry("directory")}
            disabled={busy || loading}
            aria-label={t("demo.filesNewFolder")}
            title={t("demo.filesNewFolder")}
          >
            {t("demo.filesNewFolder")}
          </button>
          <button
            type="button"
            onClick={() => inputRef.current?.click()}
            disabled={busy || loading}
            aria-label={t("demo.filesImport")}
            title={t("demo.filesImport")}
          >
            {t("demo.filesImport")}
          </button>
          <button
            type="button"
            onClick={() => archive && downloadBytes(archive, "workspace.tar")}
            disabled={!archive || loading}
            aria-label={t("demo.filesDownload")}
            title={t("demo.filesDownload")}
          >
            {t("demo.filesDownload")}
          </button>
        </div>
        <input ref={inputRef} type="file" multiple hidden onChange={handleInput} />
      </div>
      {(errorText || noticeText) && (
        <div className={`vm-files-message${errorText ? " is-error" : ""}`} role={errorText ? "alert" : "status"}>
          {errorText || noticeText}
        </div>
      )}
      <div className="vm-files-layout">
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
        <div className="vm-files-preview">
          {selectedEntry ? (
            <>
              <div className="vm-files-preview-head">
                <span title={`/workspace/${selectedEntry.path}`}>{selectedEntry.path}</span>
                <div className="vm-files-preview-actions">
                  {hasUnsaved && <span className="vm-files-unsaved">{t("demo.filesUnsaved")}</span>}
                  {preview?.text !== undefined && (
                    <>
                      <button
                        type="button"
                        onClick={() => setDraft(null)}
                        disabled={!hasUnsaved || busy}
                        aria-label={t("demo.filesRevert")}
                        title={t("demo.filesRevert")}
                      >
                        {t("demo.filesRevert")}
                      </button>
                      <button
                        type="button"
                        onClick={() => void saveDraft()}
                        disabled={!hasUnsaved || busy}
                        aria-label={t("demo.save")}
                        title={t("demo.save")}
                      >
                        {busy ? t("demo.saving") : t("demo.save")}
                      </button>
                    </>
                  )}
                  {selectedEntry.type === "file" && (
                    <button
                      type="button"
                      onClick={() => downloadBytes(selectedEntry.data, selectedEntry.path.split("/").pop())}
                      aria-label={t("demo.filesDownloadFile")}
                      title={t("demo.filesDownloadFile")}
                    >
                      {t("demo.filesDownloadFile")}
                    </button>
                  )}
                </div>
              </div>
              {selectedEntry.type === "symlink" ? (
                <div className="vm-files-preview-body"><p className="vm-files-hint">{selectedEntry.target}</p></div>
              ) : media ? (
                <MediaPreview entry={selectedEntry} media={media} t={t} />
              ) : preview?.text !== undefined ? (
                <div className="vm-files-preview-body vm-files-editor-wrap">
                  <textarea
                    className="vm-files-editor"
                    value={draft ?? preview.text}
                    onChange={(event) => setDraft(event.target.value)}
                    onKeyDown={(event) => {
                      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "s") {
                        event.preventDefault();
                        if (hasUnsaved) void saveDraft();
                      }
                    }}
                    spellCheck={false}
                    disabled={busy}
                    aria-label={selectedEntry.path}
                  />
                </div>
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
