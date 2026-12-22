// Minimal ustar/GNU-tar reader and writer for browser workspace transfers.
// Existing guest export/import streams use uncompressed tar, so the Files
// view can browse and overlay workspace files without a guest rebuild.

import { MAX_WORKSPACE_BYTES } from "./guest-channels.js";

const BLOCK = 512;
const MAX_ENTRIES = 4096;
const MAX_PATH_BYTES = 1024;
const encoder = new TextEncoder();
const decoder = new TextDecoder();

export function normalizeWorkspacePath(value) {
  if (typeof value !== "string" || value.includes("\0")) return null;
  const raw = value.replaceAll("\\", "/");
  if (raw.startsWith("/")) return null;
  const parts = [];
  for (const part of raw.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") return null;
    parts.push(part);
  }
  const path = parts.join("/");
  return encoder.encode(path).length <= MAX_PATH_BYTES ? path : null;
}

function headerString(bytes, start, length) {
  let end = start + length;
  for (let index = start; index < end; index += 1) {
    if (bytes[index] === 0) {
      end = index;
      break;
    }
  }
  return decoder.decode(bytes.subarray(start, end)).replace(/\0+$/, "").trim();
}

function parseOctal(bytes, start, length) {
  let text = decoder.decode(bytes.subarray(start, start + length)).replace(/\0/g, "").trim();
  if (!text) return 0;
  if (!/^[0-7]+$/.test(text)) throw new Error("invalid tar numeric field");
  return Number.parseInt(text, 8);
}

function parsePaxPath(data) {
  const text = decoder.decode(data);
  let offset = 0;
  let path = null;
  while (offset < text.length) {
    const space = text.indexOf(" ", offset);
    if (space < 0) break;
    const length = Number(text.slice(offset, space));
    if (!Number.isInteger(length) || length <= 0 || offset + length > text.length) break;
    const record = text.slice(space + 1, offset + length).replace(/\n$/, "");
    const equals = record.indexOf("=");
    if (equals > 0 && record.slice(0, equals) === "path") path = record.slice(equals + 1);
    offset += length;
  }
  return path;
}

/** Parse an uncompressed tar archive exported from the guest workspace. */
export function parseWorkspaceArchive(input) {
  const bytes = input instanceof Uint8Array ? input : new Uint8Array(input);
  const entries = [];
  let offset = 0;
  let totalBytes = 0;
  let pendingName = null;
  let pendingPaxPath = null;

  while (offset + BLOCK <= bytes.length) {
    let empty = true;
    for (let index = offset; index < offset + BLOCK; index += 1) {
      if (bytes[index] !== 0) {
        empty = false;
        break;
      }
    }
    if (empty) break;

    const sum = (() => {
      let value = 0;
      for (let index = offset; index < offset + BLOCK; index += 1) {
        value += index >= offset + 148 && index < offset + 156 ? 32 : bytes[index];
      }
      return value;
    })();
    const expected = parseOctal(bytes, offset + 148, 8);
    if (sum !== expected) throw new Error("invalid tar header checksum");

    const name = headerString(bytes, offset, 100);
    const prefix = headerString(bytes, offset + 345, 155);
    const size = parseOctal(bytes, offset + 124, 12);
    const mode = parseOctal(bytes, offset + 100, 8) || 0o644;
    const type = String.fromCharCode(bytes[offset + 156] || 0x30);
    const dataStart = offset + BLOCK;
    const dataEnd = dataStart + size;
    if (!Number.isSafeInteger(size) || size < 0 || dataEnd > bytes.length) {
      throw new Error("invalid tar entry size");
    }
    const nextOffset = dataStart + Math.ceil(size / BLOCK) * BLOCK;
    if (nextOffset > bytes.length) throw new Error("truncated tar entry");

    if (type === "L") {
      pendingName = decoder.decode(bytes.subarray(dataStart, dataEnd)).replace(/\0+$/, "");
      offset = nextOffset;
      continue;
    }
    if (type === "x") {
      try {
        pendingPaxPath = parsePaxPath(bytes.subarray(dataStart, dataEnd)) ?? pendingPaxPath;
      } catch {}
      offset = nextOffset;
      continue;
    }
    if (type === "g") {
      offset = nextOffset;
      continue;
    }

    const rawPath = pendingPaxPath ?? pendingName ?? (prefix ? `${prefix}/${name}` : name);
    const path = normalizeWorkspacePath(rawPath.replace(/^\.\/+/, ""));
    if (path === null) throw new Error("invalid tar entry path");
    if (entries.length >= MAX_ENTRIES) throw new Error("too many workspace entries");
    if (path) {
      const isDirectory = type === "5" || rawPath.endsWith("/");
      if (isDirectory) {
        entries.push({ path, type: "directory", mode, size: 0 });
      } else if (type === "0" || type === "\0") {
        totalBytes += size;
        if (totalBytes > MAX_WORKSPACE_BYTES) throw new Error("workspace archive is too large");
        entries.push({ path, type: "file", mode, size, data: bytes.slice(dataStart, dataEnd) });
      } else if (type === "2") {
        entries.push({
          path,
          type: "symlink",
          mode,
          size: 0,
          target: headerString(bytes, offset + 157, 100).slice(0, 512),
        });
      }
    }
    pendingName = null;
    pendingPaxPath = null;
    offset = nextOffset;
  }

  return entries;
}

function writeOctal(header, offset, length, value) {
  let rest = Math.max(0, Number(value) || 0);
  for (let index = offset + length - 2; index >= offset; index -= 1) {
    header[index] = 0x30 + (rest % 8);
    rest = Math.floor(rest / 8);
  }
  header[offset + length - 1] = 0;
}

function makeHeader(nameBytes, { mode = 0o644, size = 0, type = "0", linkname = "", prefix = null } = {}) {
  const header = new Uint8Array(BLOCK);
  header.set(nameBytes.subarray(0, 100), 0);
  if (prefix) header.set(prefix.subarray(0, 155), 345);
  writeOctal(header, 100, 8, mode);
  writeOctal(header, 108, 8, 0);
  writeOctal(header, 116, 8, 0);
  writeOctal(header, 124, 12, size);
  writeOctal(header, 136, 12, Math.floor(Date.now() / 1000));
  header.fill(32, 148, 156);
  header[156] = type.charCodeAt(0);
  const link = encoder.encode(linkname).subarray(0, 100);
  header.set(link, 157);
  header.set(encoder.encode("ustar\0"), 257);
  header[263] = 0x30;
  header[264] = 0x30;
  let checksum = 0;
  for (const byte of header) checksum += byte;
  const digits = checksum.toString(8).padStart(6, "0").slice(-6);
  for (let index = 0; index < 6; index += 1) header[148 + index] = digits.charCodeAt(index);
  header[154] = 0;
  header[155] = 32;
  return header;
}

function splitUstarName(nameBytes) {
  if (nameBytes.length <= 100) return { name: nameBytes, prefix: new Uint8Array(0) };
  for (let index = nameBytes.length - 1; index > 0; index -= 1) {
    if (nameBytes[index] !== 0x2f) continue;
    const prefix = nameBytes.subarray(0, index);
    const name = nameBytes.subarray(index + 1);
    if (name.length > 0 && name.length <= 100 && prefix.length <= 155) return { name, prefix };
  }
  return null;
}

/** Build an uncompressed tar archive from `{ path, data?, directory? }` entries. */
export function buildWorkspaceArchive(input) {
  const files = [];
  const directories = new Map();
  const addDirectory = (path) => {
    if (!path) return;
    const parts = path.split("/");
    for (let index = 1; index <= parts.length; index += 1) {
      const current = parts.slice(0, index).join("/");
      if (!directories.has(current)) directories.set(current, { path: current, type: "directory" });
    }
  };
  for (const entry of input) {
    const path = normalizeWorkspacePath(entry.path);
    if (!path) throw new Error("invalid workspace path");
    if (entry.directory) {
      addDirectory(path);
      continue;
    }
    addDirectory(path.split("/").slice(0, -1).join("/"));
    const data = entry.data instanceof Uint8Array ? entry.data : new Uint8Array(entry.data ?? 0);
    if (data.byteLength > MAX_WORKSPACE_BYTES) throw new Error("workspace archive is too large");
    files.push({ path, data, mode: entry.mode ?? 0o644 });
  }

  const combined = [];
  let total = 0;
  const push = (block) => {
    total += block.byteLength;
    if (total > MAX_WORKSPACE_BYTES) throw new Error("workspace archive is too large");
    combined.push(block);
  };
  const append = (path, data, mode, type, linkname = "") => {
    const fullName = encoder.encode(type === "5" ? (path.endsWith("/") ? path : `${path}/`) : path);
    let nameBytes;
    let prefixBytes = null;
    if (type === "L" || fullName.length <= 100) {
      nameBytes = fullName;
    } else {
      const split = splitUstarName(fullName);
      if (split) {
        nameBytes = split.name;
        prefixBytes = split.prefix;
      } else {
        const longData = new Uint8Array(fullName.length + 1);
        longData.set(fullName);
        const longHeader = makeHeader(
          encoder.encode("././@LongLink"),
          { mode: 0o644, size: longData.length, type: "L" },
        );
        push(longHeader);
        const paddedLong = new Uint8Array(Math.ceil(longData.length / BLOCK) * BLOCK);
        paddedLong.set(longData);
        push(paddedLong);
        nameBytes = fullName.subarray(0, 100);
      }
    }
    const header = makeHeader(nameBytes, { mode, size: data.byteLength, type, linkname, prefix: prefixBytes });
    push(header);
    const padded = new Uint8Array(Math.ceil(data.byteLength / BLOCK) * BLOCK);
    padded.set(data);
    push(padded);
  };
  for (const entry of [...directories.values()].sort((a, b) => a.path.localeCompare(b.path))) {
    append(entry.path, new Uint8Array(0), 0o755, "5");
  }
  for (const entry of files.sort((a, b) => a.path.localeCompare(b.path))) {
    append(entry.path, entry.data, entry.mode, "0");
  }
  const trailer = new Uint8Array(BLOCK * 2);
  push(trailer);
  const output = new Uint8Array(total);
  let offset = 0;
  for (const block of combined) {
    output.set(block, offset);
    offset += block.byteLength;
  }
  return output;
}

/** True when bytes look like UTF-8 text rather than a binary file. */
export function decodeTextFile(bytes, maxBytes = 512 * 1024) {
  if (!(bytes instanceof Uint8Array) || bytes.byteLength > maxBytes) return null;
  for (const byte of bytes.subarray(0, Math.min(bytes.length, 8192))) {
    if (byte === 0) return null;
  }
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
}

export function formatWorkspaceSize(bytes) {
  if (!Number.isFinite(bytes) || bytes < 0) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}
