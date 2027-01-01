#!/usr/bin/env python3
"""Trusted optional bundle discovery for the independent reference host.

Only an explicit, operator-selected bundle directory is inspected. The
workspace, PATH, environment and default locations are never searched. A
bundle is installed only when a closed manifest and its fixed host entry
pass ownership, permission, shape, size and digest checks. Validation is
pathname-based under the trusted-parent assumption that ancestors stay stable
during selection; production reuse should use descriptor-relative traversal.
"""

import hashlib
import json
import os
from pathlib import Path
import stat

MANIFEST_NAME = "reference-host-bundle.json"
HOST_DIRECTORY = "host"
HOST_NAME = "reference-host"
MAX_MANIFEST = 16 * 1024
MAX_HOST = 1_048_576


class BundleError(Exception):
    """Static, non-secret bundle refusal."""


def fail(message):
    raise BundleError(message)


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            fail("duplicate JSON key in bundle manifest")
        result[key] = value
    return result


def trusted_owner(info, label):
    if info.st_uid != os.geteuid():
        fail(label + " owner mismatch")
    if info.st_mode & 0o022 != 0:
        fail(label + " is group or world writable")


def read_bounded(path, limit, label):
    try:
        descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except FileNotFoundError:
        raise
    except OSError:
        fail(label + " unavailable")
    try:
        info = os.fstat(descriptor)
        if not stat.S_ISREG(info.st_mode):
            fail(label + " must be a regular file")
        trusted_owner(info, label)
        if info.st_size > limit:
            fail(label + " exceeds its size limit")
        data = bytearray()
        while len(data) <= limit:
            chunk = os.read(descriptor, min(65_536, limit + 1 - len(data)))
            if not chunk:
                break
            data.extend(chunk)
        if len(data) > limit:
            fail(label + " exceeds its size limit")
        return bytes(data), info
    except OSError:
        fail(label + " unavailable")
    finally:
        os.close(descriptor)


class BundledHost:
    def __init__(self, path, text, sha256, size):
        self.path = path
        self.text = text
        self.sha256 = sha256
        self.size = size


def discover(bundle_root):
    """Return the validated bundled host, or None when none is installed.

    ``bundle_root`` must be an explicit canonical absolute directory owned by
    the current user and not group/world writable. A missing manifest with no
    fixed host entry means the optional peer is not installed. Any partially
    installed, malformed or untrusted bundle fails closed.
    """

    if bundle_root is None:
        return None
    try:
        raw = Path(bundle_root)
    except TypeError:
        fail("bundle location is invalid")
    if not raw.is_absolute():
        fail("bundle location must be absolute")
    try:
        info = raw.lstat()
    except FileNotFoundError:
        fail("bundle location unavailable")
    except OSError:
        fail("bundle location unavailable")
    if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode):
        fail("bundle location must be a real directory")
    trusted_owner(info, "bundle location")
    try:
        if raw.resolve(strict=True) != raw:
            fail("bundle location must be canonical")
    except OSError:
        fail("bundle location unavailable")

    manifest = raw / MANIFEST_NAME
    try:
        manifest.lstat()
    except FileNotFoundError:
        host_directory = raw / HOST_DIRECTORY
        try:
            directory_info = host_directory.lstat()
        except FileNotFoundError:
            return None
        except OSError:
            fail("bundle host directory unavailable")
        if stat.S_ISLNK(directory_info.st_mode) or not stat.S_ISDIR(directory_info.st_mode):
            fail("bundle host directory must be a real directory")
        trusted_owner(directory_info, "bundle host directory")
        try:
            host_directory.resolve(strict=True)
        except OSError:
            fail("bundle host directory unavailable")
        entry = host_directory / HOST_NAME
        try:
            entry.lstat()
        except FileNotFoundError:
            return None
        except OSError:
            fail("bundle host entry unavailable")
        fail("bundle host manifest missing")
    except OSError:
        fail("bundle manifest unavailable")

    try:
        manifest_bytes, _ = read_bounded(manifest, MAX_MANIFEST, "bundle manifest")
    except FileNotFoundError:
        fail("bundle manifest unavailable")
    try:
        manifest_text = manifest_bytes.decode("utf-8")
    except UnicodeError:
        fail("bundle manifest is not UTF-8")
    try:
        document = json.loads(manifest_text, object_pairs_hook=unique_object)
    except BundleError:
        raise
    except (TypeError, ValueError, RecursionError):
        fail("invalid bundle manifest")
    if not isinstance(document, dict) or set(document) != {"v", "sha256", "bytes"}:
        fail("invalid bundle manifest shape")
    version = document["v"]
    if type(version) is not int or version != 1:
        fail("unsupported bundle manifest")
    digest = document["sha256"]
    size = document["bytes"]
    if (
        not isinstance(digest, str)
        or len(digest) != 64
        or any(character not in "0123456789abcdef" for character in digest)
    ):
        fail("bundle manifest digest is invalid")
    if not isinstance(size, int) or isinstance(size, bool) or not (1 <= size <= MAX_HOST):
        fail("bundle manifest size is invalid")

    host_directory = raw / HOST_DIRECTORY
    try:
        directory_info = host_directory.lstat()
    except OSError:
        fail("bundle host directory unavailable")
    if stat.S_ISLNK(directory_info.st_mode) or not stat.S_ISDIR(directory_info.st_mode):
        fail("bundle host directory must be a real directory")
    trusted_owner(directory_info, "bundle host directory")
    try:
        if host_directory.resolve(strict=True) != host_directory:
            fail("bundle host directory must be canonical")
    except OSError:
        fail("bundle host directory unavailable")

    entry = host_directory / HOST_NAME
    try:
        entry_info = entry.lstat()
    except FileNotFoundError:
        fail("bundle host unavailable")
    except OSError:
        fail("bundle host unavailable")
    if stat.S_ISLNK(entry_info.st_mode) or not stat.S_ISREG(entry_info.st_mode):
        fail("bundle host must be a regular file")
    try:
        if entry.resolve(strict=True) != entry:
            fail("bundle host must be canonical")
    except OSError:
        fail("bundle host unavailable")
    try:
        host_bytes, _ = read_bounded(entry, MAX_HOST, "bundle host")
    except FileNotFoundError:
        fail("bundle host unavailable")
    if len(host_bytes) != size:
        fail("bundle host size mismatch")
    if hashlib.sha256(host_bytes).hexdigest() != digest:
        fail("bundle host digest mismatch")
    try:
        text = host_bytes.decode("utf-8")
    except UnicodeError:
        fail("bundle host is not UTF-8")
    first, separator, _ = text.partition("\n")
    if not separator or not first.startswith("#!"):
        fail("bundle host is not an executable script")
    return BundledHost(entry, text, digest, size)
