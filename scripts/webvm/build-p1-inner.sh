#!/bin/bash
# Reproducible P1 guest image builder. Runs inside the Linux amd64 builder.
#
# Buildroot 2026.08 was evaluated and rejected for this emulated builder:
# linux/Config.in unconditionally selects host-kmod, which pulls host-meson and
# a from-source host-cmake build. This script uses the same pinned toolchain,
# kernel, BusyBox, libcap and Bubblewrap sources directly instead. Buildroot
# configuration remains under packaging/webvm for reference/native builders.
set -euo pipefail

SRC=${1:?usage: build-p1-inner.sh SRC OUT CACHE}
OUT=${2:?}
CACHE=${3:?}
WORK=/work
SOURCE_DATE_EPOCH=1797494600
BUILD_ID=$(tr -d '\r\n' <"$SRC/packaging/webvm/rootfs/etc/nxa-webvm/build-id")

NXA_ESBUILD=${NXA_ESBUILD:-esbuild}
if [ "$("$NXA_ESBUILD" --version 2>/dev/null || true)" != 0.28.2 ]; then
    echo 'Set NXA_ESBUILD to the esbuild 0.28.2 executable for Web asset minification.' >&2
    exit 1
fi
export NXA_ESBUILD

TOOLCHAIN_URL=https://musl.cc/i686-linux-musl-cross.tgz
TOOLCHAIN_SHA256=93bd5504d5d0349258c43d7a668b506acbd627d31c0843a96e4b4c47b27a0180
LINUX_VERSION=6.18.7
LINUX_URL=https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.18.7.tar.xz
LINUX_SOURCE_SHA256=b726a4d15cf9ae06219b56d87820776e34d89fbc137e55fb54a9b9c3015b8f1e
KERNEL_BZIMAGE_SHA256=76cb0e1b505a8fe8de261ba2a775fb4c2f08c541101ab4e53f8ed91d26ceafbe
BUSYBOX_VERSION=1.38.0
BUSYBOX_URL=https://busybox.net/downloads/busybox-1.38.0.tar.bz2
BUSYBOX_SOURCE_SHA256=34f9ea6ff8636f2c9241153b9114eefa9e65674a45318ae1ef95bb5f31c53bb2
QUICKJS_VERSION=2026-06-04
QUICKJS_URL=https://bellard.org/quickjs/quickjs-2026-06-04.tar.xz
QUICKJS_SOURCE_SHA256=b376e839b322978313d929fd20663b11ba58b75df5a46c126dd19ea2fa70ad2a
LIBCAP_VERSION=2.78
LIBCAP_URL=https://www.kernel.org/pub/linux/libs/security/linux-privs/libcap2/libcap-2.78.tar.xz
LIBCAP_SOURCE_SHA256=0d621e562fd932ccf67b9660fb018e468a683d7b827541df27813228c996bb11
BUBBLEWRAP_VERSION=0.13.1
BUBBLEWRAP_URL=https://github.com/containers/bubblewrap/releases/download/v0.13.1/bubblewrap-0.13.1.tar.xz
BUBBLEWRAP_SOURCE_SHA256=0e85c8702248b8dd64144f594147553650cdd0e4c951690345faace79c217c4d

export SOURCE_DATE_EPOCH
mkdir -p "$OUT" "$CACHE/downloads" "$CACHE/cargo-home" "$CACHE/cargo-target" \
    "$CACHE/installer" "$WORK"

sha256_of() {
    sha256sum "$1" | awk '{print $1}'
}

fetch_pinned() {
    local path=$1 url=$2 expected=$3
    if [ ! -f "$path" ] || [ "$(sha256_of "$path")" != "$expected" ]; then
        rm -f "$path"
        echo "downloading $url"
        curl -fsSL --retry 3 "$url" -o "$path.part"
        if [ "$(sha256_of "$path.part")" != "$expected" ]; then
            echo "checksum mismatch for $url" >&2
            exit 1
        fi
        mv "$path.part" "$path"
    fi
}

TOOLCHAIN_TARBALL="$CACHE/downloads/i686-linux-musl-cross.tgz"
LINUX_TARBALL="$CACHE/downloads/linux-$LINUX_VERSION.tar.xz"
BUSYBOX_TARBALL="$CACHE/downloads/busybox-$BUSYBOX_VERSION.tar.bz2"
QUICKJS_TARBALL="$CACHE/downloads/quickjs-$QUICKJS_VERSION.tar.xz"
LIBCAP_TARBALL="$CACHE/downloads/libcap-$LIBCAP_VERSION.tar.xz"
BWRAP_TARBALL="$CACHE/downloads/bubblewrap-$BUBBLEWRAP_VERSION.tar.xz"
fetch_pinned "$TOOLCHAIN_TARBALL" "$TOOLCHAIN_URL" "$TOOLCHAIN_SHA256"
fetch_pinned "$LINUX_TARBALL" "$LINUX_URL" "$LINUX_SOURCE_SHA256"
fetch_pinned "$BUSYBOX_TARBALL" "$BUSYBOX_URL" "$BUSYBOX_SOURCE_SHA256"
fetch_pinned "$QUICKJS_TARBALL" "$QUICKJS_URL" "$QUICKJS_SOURCE_SHA256"
fetch_pinned "$LIBCAP_TARBALL" "$LIBCAP_URL" "$LIBCAP_SOURCE_SHA256"
fetch_pinned "$BWRAP_TARBALL" "$BUBBLEWRAP_URL" "$BUBBLEWRAP_SOURCE_SHA256"

# --- Pinned cross toolchain -------------------------------------------------
rm -rf /toolchain
mkdir -p /toolchain
tar -xzf "$TOOLCHAIN_TARBALL" --strip-components=1 -C /toolchain
# Only C is needed. Removing optional language frontends keeps the toolchain
# small and avoids requiring C++/Fortran/D/OpenMP runtime packages in the guest.
rm -f /toolchain/bin/i686-linux-musl-g++ /toolchain/bin/i686-linux-musl-c++ \
    /toolchain/bin/i686-linux-musl-gfortran /toolchain/bin/i686-linux-musl-gdc
find /toolchain/libexec/gcc/i686-linux-musl -maxdepth 2 \
    \( -name cc1plus -o -name f951 -o -name d21 \) -delete
export PATH="/toolchain/bin:$PATH"
CROSS=i686-linux-musl-
"${CROSS}gcc" --version >/dev/null

# --- Installer --------------------------------------------------------------
INSTALLER="$CACHE/installer/nxa-webvm-install"
"${CROSS}gcc" -std=c11 -Os -static -no-pie -s -Wall -Wextra -Werror \
    -o "$INSTALLER" \
    "$SRC/packaging/webvm/installer/nxa-webvm-install.c" \
    "$SRC/packaging/webvm/installer/sha256.c"
file "$INSTALLER"
cp "$INSTALLER" "$OUT/nxa-webvm-install"
AGENT="$CACHE/installer/nxa-webvm-agent"
"${CROSS}gcc" -std=c11 -Os -static -no-pie -s -Wall -Wextra -Werror \
    -o "$AGENT" "$SRC/packaging/webvm/agent/nxa-webvm-agent.c"
file "$AGENT"
cp "$AGENT" "$OUT/nxa-webvm-agent"

# --- QuickJS browser-guest runtime -----------------------------------------
rm -rf "$WORK/quickjs"
mkdir -p "$WORK/quickjs"
tar -xJf "$QUICKJS_TARBALL" --strip-components=1 -C "$WORK/quickjs"
make -C "$WORK/quickjs" CROSS_PREFIX="$CROSS" repl.c >/dev/null
make -C "$WORK/quickjs" CROSS_PREFIX="$CROSS" \
    LDFLAGS="-static -no-pie -s" LIBS="-lm -lpthread" qjs >/dev/null
QJS_BINARY="$WORK/quickjs/qjs"
test -x "$QJS_BINARY"
file "$QJS_BINARY"

# --- nxa package (installed by the guest installer, not baked in) ----------
export RUSTUP_TOOLCHAIN=1.99.0
export CARGO_HOME="$CACHE/cargo-home"
export CARGO_TARGET_DIR="$CACHE/cargo-target"
export CARGO_TARGET_I686_UNKNOWN_LINUX_MUSL_LINKER=i686-linux-gnu-gcc
cargo build --manifest-path "$SRC/Cargo.toml" -p nxa-cli --locked \
    --profile release-linux-package --target i686-unknown-linux-musl
NXA_BINARY="$CARGO_TARGET_DIR/i686-unknown-linux-musl/release-linux-package/nxa"
test -f "$NXA_BINARY"
file "$NXA_BINARY"
cp "$NXA_BINARY" "$OUT/nxa-i686-linux-musl"
chmod 0755 "$OUT/nxa-i686-linux-musl"

# --- Provider Bridge origins (single source: nxa-config presets) ------------
PROVIDER_ORIGINS="$WORK/provider-origins.txt"
cargo run --quiet --manifest-path "$SRC/Cargo.toml" -p nxa-config \
    --example provider-origins --locked >"$PROVIDER_ORIGINS"
test -s "$PROVIDER_ORIGINS"

# --- libcap target library (for static Bubblewrap) --------------------------
rm -rf "$WORK/libcap-src" "$WORK/sysroot"
mkdir -p "$WORK/libcap-src" "$WORK/sysroot"
tar -xJf "$LIBCAP_TARBALL" --strip-components=1 -C "$WORK/libcap-src"
make -C "$WORK/libcap-src/libcap" -j"$(nproc)" \
    CC="${CROSS}gcc" AR="${CROSS}ar" RANLIB="${CROSS}ranlib" OBJCOPY="${CROSS}objcopy" \
    CROSS_COMPILE="$CROSS" BUILD_CC=/usr/bin/cc BUILD_CFLAGS="-O2" CFLAGS="-O2" \
    lib=lib prefix=/usr SHARED=no PTHREADS=yes >/dev/null
make -C "$WORK/libcap-src/libcap" \
    CC="${CROSS}gcc" AR="${CROSS}ar" RANLIB="${CROSS}ranlib" OBJCOPY="${CROSS}objcopy" \
    CROSS_COMPILE="$CROSS" BUILD_CC=/usr/bin/cc BUILD_CFLAGS="-O2" CFLAGS="-O2" \
    lib=lib prefix=/usr SHARED=no PTHREADS=yes DESTDIR="$WORK/sysroot" install >/dev/null
rm -f "$WORK/sysroot/lib/libcap.so"* "$WORK/sysroot/usr/lib/libcap.so"*
test -f "$WORK/sysroot/usr/include/sys/capability.h"
test -f "$WORK/sysroot/usr/lib/pkgconfig/libcap.pc"
test -f "$WORK/sysroot/usr/lib/libcap.a"

# --- Bubblewrap 0.13.1, statically linked (Profile A) -----------------------
rm -rf "$WORK/bubblewrap-src" "$WORK/bubblewrap-build"
mkdir -p "$WORK/bubblewrap-src"
tar -xJf "$BWRAP_TARBALL" --strip-components=1 -C "$WORK/bubblewrap-src"
cat >"$WORK/musl-cross.ini" <<EOF
[binaries]
c = '/toolchain/bin/i686-linux-musl-gcc'
ar = '/toolchain/bin/i686-linux-musl-ar'
strip = '/toolchain/bin/i686-linux-musl-strip'
pkgconfig = '/usr/bin/pkg-config'
[properties]
sys_root = '$WORK/sysroot'
[built-in options]
c_args = ['-I$WORK/sysroot/usr/include']
c_link_args = ['-L$WORK/sysroot/lib', '-L$WORK/sysroot/usr/lib', '-static']
[host_machine]
system = 'linux'
cpu_family = 'x86'
cpu = 'i686'
endian = 'little'
EOF
PKG_CONFIG_SYSROOT_DIR="$WORK/sysroot" \
PKG_CONFIG_LIBDIR="$WORK/sysroot/usr/lib/pkgconfig:$WORK/sysroot/usr/share/pkgconfig" \
meson setup "$WORK/bubblewrap-build" "$WORK/bubblewrap-src" \
    --cross-file "$WORK/musl-cross.ini" --buildtype=release \
    -Dbash_completion=disabled -Dman=disabled -Dselinux=disabled \
    -Dtests=false -Dzsh_completion=disabled -Dassume_kernel=6.18.7 \
    -Ddefault_library=static
ninja -C "$WORK/bubblewrap-build" bwrap
"${CROSS}strip" --strip-all "$WORK/bubblewrap-build/bwrap"
BWRAP_BINARY="$CACHE/bubblewrap/bwrap"
mkdir -p "$(dirname "$BWRAP_BINARY")"
cp "$WORK/bubblewrap-build/bwrap" "$BWRAP_BINARY"
chmod 0755 "$BWRAP_BINARY"
file "$BWRAP_BINARY" | grep -Eq 'statically linked|static-pie linked'

# --- Linux kernel -----------------------------------------------------------
# The kernel bytes depend only on these inputs. Cache a verified bzImage under
# dist/webvm/cache/kernel/<key>/ and rebuild only when an input changes; the
# pinned hash rejects corrupted cache entries or accidental toolchain/config
# drift. Update KERNEL_BZIMAGE_SHA256 deliberately after a reviewed rebuild.
KERNEL_CACHE_KEY=$(
    printf '%s\n' \
        webvm-kernel-cache-v1 \
        "$LINUX_VERSION" \
        "$LINUX_SOURCE_SHA256" \
        "$(sha256_of "$SRC/packaging/webvm/linux.config")" \
        "$TOOLCHAIN_SHA256" \
        "$KERNEL_BZIMAGE_SHA256" \
        "$SOURCE_DATE_EPOCH" \
        | sha256sum | awk '{print $1}'
)
KERNEL_CACHE_DIR="$CACHE/kernel/$KERNEL_CACHE_KEY"
KERNEL_CACHED="$KERNEL_CACHE_DIR/bzImage"
if [ -f "$KERNEL_CACHED" ] && [ "$(sha256_of "$KERNEL_CACHED")" = "$KERNEL_BZIMAGE_SHA256" ]; then
    echo "reusing cached kernel $KERNEL_CACHE_KEY (sha256 $KERNEL_BZIMAGE_SHA256)"
else
    echo "building kernel $LINUX_VERSION (cache miss for $KERNEL_CACHE_KEY)"
    rm -rf "$WORK/linux" "$WORK/kbuild"
    mkdir -p "$WORK/linux" "$WORK/kbuild"
    tar -xJf "$LINUX_TARBALL" --strip-components=1 -C "$WORK/linux"
    cp "$SRC/packaging/webvm/linux.config" "$WORK/kbuild/.config"
    make -C "$WORK/linux" O="$WORK/kbuild" ARCH=x86 CROSS_COMPILE="$CROSS" \
        olddefconfig >/dev/null
    # Several syscall/config requirements found in P0 are made explicit here:
    # POSIX timers + compat 32-bit time for musl/Rust, virtio console for the
    # installer, and namespaces/cgroups for Bubblewrap.
    # tmpfs must expose fileattr/xattr support so atomic host_write and
    # host_patch replacements can preserve file metadata on the workspace tmpfs.
    grep -q '^CONFIG_TMPFS_XATTR=y$' "$WORK/kbuild/.config"
    grep -q '^CONFIG_POSIX_TIMERS=y$' "$WORK/kbuild/.config"
    grep -q '^CONFIG_COMPAT_32BIT_TIME=y$' "$WORK/kbuild/.config"
    grep -q '^CONFIG_VIRTIO_CONSOLE=y$' "$WORK/kbuild/.config"
    grep -q '^CONFIG_USER_NS=y$' "$WORK/kbuild/.config"
    grep -q '^CONFIG_IPC_NS=y$' "$WORK/kbuild/.config"
    grep -q '^CONFIG_NET_NS=y$' "$WORK/kbuild/.config"
    grep -q '^CONFIG_PID_NS=y$' "$WORK/kbuild/.config"
    KBUILD_BUILD_USER=build KBUILD_BUILD_HOST=webvm \
    KBUILD_BUILD_TIMESTAMP="@$SOURCE_DATE_EPOCH" \
        make -C "$WORK/linux" O="$WORK/kbuild" ARCH=x86 CROSS_COMPILE="$CROSS" \
        -j"$(nproc)" bzImage >/dev/null
    test -f "$WORK/kbuild/arch/x86/boot/bzImage"
    BUILT_SHA256=$(sha256_of "$WORK/kbuild/arch/x86/boot/bzImage")
    if [ "$BUILT_SHA256" != "$KERNEL_BZIMAGE_SHA256" ]; then
        echo "kernel sha256 $BUILT_SHA256 does not match pinned $KERNEL_BZIMAGE_SHA256" >&2
        echo "review the input change, then update KERNEL_BZIMAGE_SHA256 intentionally" >&2
        exit 1
    fi
    mkdir -p "$KERNEL_CACHE_DIR"
    cp "$WORK/kbuild/arch/x86/boot/bzImage" "$KERNEL_CACHED.tmp"
    mv "$KERNEL_CACHED.tmp" "$KERNEL_CACHED"
fi
cp "$KERNEL_CACHED" "$OUT/nxa-webvm-bzImage"

# --- BusyBox 1.38.0 static (including vi, script and httpd) -----------------
rm -rf "$WORK/busybox"
mkdir -p "$WORK/busybox"
tar -xjf "$BUSYBOX_TARBALL" --strip-components=1 -C "$WORK/busybox"
for patch_file in "$SRC"/packaging/webvm/patches/busybox/*.patch; do
    patch -s -d "$WORK/busybox" -p1 <"$patch_file"
done
cp "$SRC/packaging/webvm/busybox.config" "$WORK/busybox/.config"
make -C "$WORK/busybox" ARCH=i386 CROSS_COMPILE="$CROSS" oldconfig </dev/null >/dev/null
grep -q '^CONFIG_STATIC=y$' "$WORK/busybox/.config"
grep -q '^CONFIG_SCRIPT=y$' "$WORK/busybox/.config"
grep -q '^CONFIG_VI=y$' "$WORK/busybox/.config"
grep -q '^CONFIG_HTTPD=y$' "$WORK/busybox/.config"
grep -q '^CONFIG_FEATURE_HTTPD_CGI=y$' "$WORK/busybox/.config"
grep -q '^CONFIG_FEATURE_HTTPD_CONFIG_WITH_SCRIPT_INTERPR=y$' "$WORK/busybox/.config"
if ! make -C "$WORK/busybox" ARCH=i386 CROSS_COMPILE="$CROSS" -j4 \
    >"$CACHE/busybox-build.log" 2>&1; then
    tail -40 "$CACHE/busybox-build.log" >&2
    exit 1
fi

# --- Guest root filesystem --------------------------------------------------
ROOTFS="$WORK/rootfs"
rm -rf "$ROOTFS"
mkdir -p "$ROOTFS"
make -C "$WORK/busybox" ARCH=i386 CROSS_COMPILE="$CROSS" \
    CONFIG_PREFIX="$ROOTFS" install >/dev/null
cp -R "$SRC/packaging/webvm/rootfs/." "$ROOTFS/"
install -D -m 0755 "$INSTALLER" "$ROOTFS/usr/libexec/nxa-webvm-install"
install -D -m 0755 "$AGENT" "$ROOTFS/usr/libexec/nxa-webvm-agent"
install -D -m 0755 "$BWRAP_BINARY" "$ROOTFS/usr/bin/bwrap"
install -D -m 0755 "$QJS_BINARY" "$ROOTFS/usr/bin/qjs"
install -D -m 0644 "$WORK/quickjs/LICENSE" "$ROOTFS/usr/share/nxa-webvm/qjs/LICENSE"
chmod 0755 "$ROOTFS/usr/bin/nxa-qjs"
# nxa's Linux sandbox probe executes /usr/bin/true inside Bubblewrap.
ln -sf ../../bin/busybox "$ROOTFS/usr/bin/true"
chmod 0755 "$ROOTFS/init" "$ROOTFS/etc/init.d/rcS"
mkdir -p "$ROOTFS/dev" "$ROOTFS/proc" "$ROOTFS/sys" "$ROOTFS/tmp" \
    "$ROOTFS/run" "$ROOTFS/workspace" "$ROOTFS/root" "$ROOTFS/home/nxa"
chmod 1777 "$ROOTFS/tmp" "$ROOTFS/run"
chown 1000:1000 "$ROOTFS/home/nxa"
test ! -e "$ROOTFS/usr/bin/nxa"
test "$(cat "$ROOTFS/etc/nxa-webvm/build-id" | tr -d '\r\n')" = "$BUILD_ID"

# Normalize metadata and archive deterministically.
find "$ROOTFS" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
(
    cd "$ROOTFS"
    find . -print0 | LC_ALL=C sort -z | cpio --reproducible --null -o -H newc --quiet >"$WORK/rootfs.cpio"
)
# Keep the existing kernel's gzip initramfs format: enabling xz or zstd
# decompression would require rebuilding the website kernel. Zopfli emits a
# standard gzip stream, reducing the download without changing the inflate
# path used at boot.
zopfli -c "$WORK/rootfs.cpio" >"$OUT/nxa-webvm-rootfs.cpio.gz"
rm -f "$WORK/rootfs.cpio"
chmod 0644 "$OUT/nxa-webvm-bzImage" "$OUT/nxa-webvm-rootfs.cpio.gz"

ROOTFS_LIST="$CACHE/rootfs.list"
gzip -dc "$OUT/nxa-webvm-rootfs.cpio.gz" | cpio -it --quiet >"$ROOTFS_LIST"
grep -qx '^init$' "$ROOTFS_LIST"
grep -qx 'usr/libexec/nxa-webvm-install' "$ROOTFS_LIST"
grep -qx 'usr/libexec/nxa-webvm-agent' "$ROOTFS_LIST"
grep -qx 'etc/nxa-webvm/build-id' "$ROOTFS_LIST"
grep -qx 'etc/nxa-webvm/guest-ports' "$ROOTFS_LIST"
grep -qx 'workspace/AGENTS.md' "$ROOTFS_LIST"
grep -qx 'workspace/site/index.html' "$ROOTFS_LIST"
grep -qx 'etc/httpd.conf' "$ROOTFS_LIST"
grep -qx 'bin/vi' "$ROOTFS_LIST"
grep -qx 'usr/bin/bwrap' "$ROOTFS_LIST"
grep -qx 'usr/bin/qjs' "$ROOTFS_LIST"
grep -qx 'usr/bin/nxa-qjs' "$ROOTFS_LIST"
grep -qx 'usr/share/nxa-webvm/qjs/web.js' "$ROOTFS_LIST"
grep -qx 'usr/share/nxa-webvm/qjs/run.js' "$ROOTFS_LIST"
grep -qx 'usr/share/nxa-webvm/qjs/LICENSE' "$ROOTFS_LIST"
grep -qx 'usr/bin/true' "$ROOTFS_LIST"
test -x "$ROOTFS/usr/bin/nxa-qjs"
test -x "$ROOTFS/usr/bin/qjs"
grep -q '^nxa:x:1000:1000:' "$ROOTFS/etc/passwd"
grep -q '^nxa:x:1000:' "$ROOTFS/etc/group"
grep -q '^export NXA_WEBVM_PROVIDER_SOCKET=/run/nxa-webvm/provider.sock$' "$ROOTFS/etc/profile"
if grep -q '^usr/bin/nxa$' "$ROOTFS_LIST"; then
    echo "base image unexpectedly contains /usr/bin/nxa" >&2
    exit 1
fi

NXA_VERSION=$(awk -F'"' '/^version = / {print $2; exit}' "$SRC/crates/nxa-cli/Cargo.toml")
python3 -B "$SRC/scripts/webvm/write-manifest.py" \
    --out "$OUT/manifest.json" \
    --kernel "$OUT/nxa-webvm-bzImage" \
    --rootfs "$OUT/nxa-webvm-rootfs.cpio.gz" \
    --package "$OUT/nxa-i686-linux-musl" \
    --installer "$OUT/nxa-webvm-install" \
    --agent "$OUT/nxa-webvm-agent" \
    --guest-ports-file "$ROOTFS/etc/nxa-webvm/guest-ports" \
    --provider-origins-file "$PROVIDER_ORIGINS" \
    --build-id "$BUILD_ID" \
    --nxa-version "$NXA_VERSION" \
    --toolchain-url "$TOOLCHAIN_URL" \
    --toolchain-sha256 "$TOOLCHAIN_SHA256" \
    --linux-source-sha256 "$LINUX_SOURCE_SHA256" \
    --busybox-source-sha256 "$BUSYBOX_SOURCE_SHA256" \
    --quickjs-version "$QUICKJS_VERSION" \
    --quickjs-source-sha256 "$QUICKJS_SOURCE_SHA256" \
    --libcap-version "$LIBCAP_VERSION" \
    --libcap-sha256 "$LIBCAP_SOURCE_SHA256" \
    --bubblewrap-version "$BUBBLEWRAP_VERSION" \
    --bubblewrap-sha256 "$BUBBLEWRAP_SOURCE_SHA256"

# Every origin exported from nxa-config must be present in the manifest.
python3 -B - "$OUT/manifest.json" "$PROVIDER_ORIGINS" <<'PY'
import json, sys
from pathlib import Path
manifest = json.loads(Path(sys.argv[1]).read_text())
expected = sorted(
    line.strip()
    for line in Path(sys.argv[2]).read_text().splitlines()
    if line.strip() and not line.startswith("#")
)
actual = manifest["providerBridge"]["allowedOrigins"]
missing = [origin for origin in expected if origin not in actual]
if missing:
    raise SystemExit(f"manifest is missing provider bridge origins: {missing}")
if actual != expected:
    raise SystemExit(f"manifest provider bridge origins differ from nxa-config: {actual} != {expected}")
PY

echo "WebVM image and manifest written to $OUT"
