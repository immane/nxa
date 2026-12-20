#!/bin/sh
# Assemble the P0 initramfs from a built static BusyBox and nxa binary.
# Run inside the Linux builder so cpio records root ownership and permissions.
set -eu

BUSYBOX_DIR=${1:?usage: assemble-rootfs.sh BUSYBOX_DIR NXA_BINARY ROOTFS_DIR OVERLAY_DIR OUTPUT_CPIO_GZ}
NXA_BINARY=${2:?}
ROOTFS_DIR=${3:?}
OVERLAY_DIR=${4:?}
OUTPUT=${5:?}
CROSS_COMPILE=${CROSS_COMPILE:-i686-linux-gnu-}

mkdir -p "$ROOTFS_DIR"
find "$ROOTFS_DIR" -mindepth 1 -maxdepth 1 -exec rm -rf {} +
make -C "$BUSYBOX_DIR" ARCH=i386 CROSS_COMPILE="$CROSS_COMPILE" \
    CONFIG_PREFIX="$ROOTFS_DIR" install >/dev/null
install -D -m 0755 "$NXA_BINARY" "$ROOTFS_DIR/usr/bin/nxa"
cp -R "$OVERLAY_DIR/." "$ROOTFS_DIR/"
chmod 0755 "$ROOTFS_DIR/etc/init.d/rcS"
mkdir -p "$ROOTFS_DIR/dev" "$ROOTFS_DIR/proc" "$ROOTFS_DIR/sys" \
    "$ROOTFS_DIR/tmp" "$ROOTFS_DIR/run" "$ROOTFS_DIR/workspace" "$ROOTFS_DIR/root"
chmod 1777 "$ROOTFS_DIR/tmp" "$ROOTFS_DIR/run"
mkdir -p "$(dirname "$OUTPUT")"
(
    cd "$ROOTFS_DIR"
    find . -print0 | cpio --null -o -H newc --quiet | gzip -9 >"$OUTPUT"
)
