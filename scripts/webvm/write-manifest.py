#!/usr/bin/env python3
"""Write the immutable browser-guest manifest for immutable publishing."""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
from urllib.parse import urlsplit

MAX_BASE_IMAGE_BYTES = 10_000_000
MAX_PROVIDER_ORIGINS = 32


def provider_origins(path: Path) -> list[str]:
    origins: list[str] = []
    seen: set[str] = set()
    for raw_line in path.read_text().splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        parsed = urlsplit(line)
        if (
            parsed.scheme != "https"
            or not parsed.netloc
            or parsed.username is not None
            or parsed.password is not None
            or parsed.path not in ("", "/")
            or parsed.query
            or parsed.fragment
            or f"https://{parsed.netloc}" != line
        ):
            raise SystemExit(f"invalid provider bridge origin: {line!r}")
        if line in seen:
            raise SystemExit(f"duplicate provider bridge origin: {line}")
        seen.add(line)
        origins.append(line)
        if len(origins) > MAX_PROVIDER_ORIGINS:
            raise SystemExit(f"too many provider bridge origins (max {MAX_PROVIDER_ORIGINS})")
    if not origins:
        raise SystemExit("provider bridge origins file is empty")
    return sorted(origins)


def file_record(path: Path) -> dict:
    data = path.read_bytes()
    return {
        "path": path.name,
        "bytes": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--kernel", type=Path, required=True)
    parser.add_argument("--rootfs", type=Path, required=True)
    parser.add_argument("--package", type=Path, required=True)
    parser.add_argument("--installer", type=Path, required=True)
    parser.add_argument("--agent", type=Path, required=True)
    parser.add_argument("--guest-ports-file", type=Path, required=True)
    parser.add_argument("--provider-origins-file", type=Path, required=True)
    parser.add_argument("--build-id", required=True)
    parser.add_argument("--nxa-version", required=True)
    parser.add_argument("--toolchain-url", required=True)
    parser.add_argument("--toolchain-sha256", required=True)
    parser.add_argument("--linux-source-sha256", required=True)
    parser.add_argument("--busybox-source-sha256", required=True)
    parser.add_argument("--quickjs-version", required=True)
    parser.add_argument("--quickjs-source-sha256", required=True)
    parser.add_argument("--libcap-version", required=True)
    parser.add_argument("--libcap-sha256", required=True)
    parser.add_argument("--bubblewrap-version", required=True)
    parser.add_argument("--bubblewrap-sha256", required=True)
    args = parser.parse_args()

    kernel = file_record(args.kernel)
    rootfs = file_record(args.rootfs)
    package = file_record(args.package)
    installer = file_record(args.installer)
    agent = file_record(args.agent)
    allowed_ports: list[int] = []
    for raw_line in args.guest_ports_file.read_text().splitlines():
        line = raw_line.split("#", 1)[0].strip()
        if not line:
            continue
        if not line.isdigit():
            raise SystemExit(f"invalid guest port entry: {raw_line!r}")
        port = int(line, 10)
        if port < 1 or port > 65535 or port in allowed_ports or len(allowed_ports) >= 16:
            raise SystemExit(f"invalid or duplicate guest port: {port}")
        allowed_ports.append(port)
    allowed_ports.sort()
    base_bytes = kernel["bytes"] + rootfs["bytes"]
    if base_bytes > MAX_BASE_IMAGE_BYTES:
        raise SystemExit(f"base Linux image is {base_bytes} bytes, over {MAX_BASE_IMAGE_BYTES}")
    if not args.build_id or len(args.build_id) > 63:
        raise SystemExit("invalid build id")
    allowed_origins = provider_origins(args.provider_origins_file)

    manifest = {
        "schema": 1,
        "artifactVersion": 1,
        "guestBuildId": args.build_id,
        "nxaVersion": args.nxa_version,
        "target": "i686-unknown-linux-musl",
        "buildProfile": "release-linux-package",
        "rust": "1.99.0",
        "linux": {
            "version": "6.18.7",
            "sourceSha256": args.linux_source_sha256,
            "kernel": kernel,
        },
        "busybox": {
            "version": "1.38.0",
            "sourceSha256": args.busybox_source_sha256,
        },
        "quickjs": {
            "version": args.quickjs_version,
            "sourceSha256": args.quickjs_source_sha256,
        },
        "execution": {
            "profile": "A",
            "sandbox": "bubblewrap",
            "bubblewrapVersion": args.bubblewrap_version,
            "bubblewrapSourceSha256": args.bubblewrap_sha256,
            "libcapVersion": args.libcap_version,
            "libcapSourceSha256": args.libcap_sha256,
        },
        "toolchain": {
            "name": "musl.cc i686-linux-musl-cross, gcc 11.2.1",
            "url": args.toolchain_url,
            "archiveSha256": args.toolchain_sha256,
        },
        "image": {
            "kernel": kernel,
            "rootfs": rootfs,
            "baseBytes": base_bytes,
            "baseLimitBytes": MAX_BASE_IMAGE_BYTES,
            "memoryBytes": 128 * 1024 * 1024,
            "cmdline": "console=ttyS0,115200 rdinit=/init panic=-1",
        },
        "package": {
            **package,
            "installer": installer,
            "installerProtocol": 1,
            "maxPackageBytes": 16 * 1024 * 1024,
            "maxChunkBytes": 4000,
        },
        "channels": {
            "agent": agent,
            "ptyProtocol": 1,
            "webProtocol": 2,
            "workspaceExport": {
                "protocol": 1,
                "format": "tar",
                "root": "/workspace",
                "maxBytes": 16777216,
                "owner": {"uid": 1000, "gid": 1000},
                "frames": {"export": 5, "import": 6, "data": 7, "end": 8},
                "notes": "NXW1 control frames on hvc3; archive bytes are streamed as RESPONSE frames and CLOSE/ERROR terminates the transfer.",
            },
            "frameHeaderBytes": 12,
            "maxPayloadBytes": 4000,
            "channels": {"installer": "hvc0", "tui": "hvc1", "shell": "hvc2", "web": "hvc3"},
            "runtimeUser": {"name": "nxa", "uid": 1000, "gid": 1000},
            "guestPortProxy": {
                "protocol": 1,
                "targetHost": "127.0.0.1",
                "allowlistFile": "/etc/nxa-webvm/guest-ports",
                "allowedPorts": allowed_ports,
                "allowedMethods": ["GET", "HEAD", "POST"],
                "maxConcurrentStreams": 4,
                "maxRequestBytes": 65536,
                "maxResponseBytes": 1048576,
                "openPort": "optional BE16 payload on WEB_OPEN; empty selects the managed nxa server",
                "authentication": "managed nxa target injects the per-boot bearer and strips caller Host/Authorization; allowlisted guest ports preserve caller Authorization/Cookie and never receive the nxa bearer",
            },
        },
        "checkpoint": {
            "format": 1,
            "index": "IndexedDB",
            "blobStorage": ["OPFS", "IndexedDB"],
            "state": "v86 save_state/restore_state",
            "workspaceExport": "NXW1 hvc3 tar transfer",
            "locks": "Web Locks exclusive per namespace",
            "integrity": "SHA-256 length and digest verification before pointer commit and restore",
            "maxGenerations": 4,
            "defaultNamespace": "default",
            "notes": "Snapshots are browser-local and sensitive. Keep state/workspace blobs local, never log or telemetry them, and provide a non-persistent session option.",
        },
        "providerBridge": {
            "protocol": 1,
            "channel": "hvc0",
            "socket": "/run/nxa-webvm/provider.sock",
            "env": "NXA_WEBVM_PROVIDER_SOCKET",
            "frameMagic": "NXB1",
            "maxPayloadBytes": 4000,
            "maxMetadataBytes": 16384,
            "maxRequestBytes": 8388608,
            "modes": ["direct", "offline"],
            "httpsOnly": True,
            "allowedOrigins": allowed_origins,
            "notes": "Provider requests are opt-in via NXA_WEBVM_PROVIDER_SOCKET; native nxa keeps direct TLS. hvc0 is reused only after the installer exits; browser Worker forwards admitted HTTPS requests through Direct/Offline bridge.",
        },
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    print(json.dumps({"out": str(args.out), "baseBytes": base_bytes, "packageBytes": package["bytes"]}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
