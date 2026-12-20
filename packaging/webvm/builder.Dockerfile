# Linux builder for the browser guest spike. Run with --platform linux/amd64.
# Keep this separate from the release-image Dockerfiles: it is a developer build
# environment, not part of the host runtime.
FROM rust:1.99.0-bookworm

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        bc bison bzip2 cpio file flex gcc-i686-linux-gnu gperf git libc6-dev-i386-cross \
        libncurses-dev libssl-dev make meson ninja-build perl pkg-config python3 \
        qemu-system-x86 rsync unzip wget xz-utils \
    && rm -rf /var/lib/apt/lists/*

# rust-toolchain.toml asks for `stable`, which may be newer than the image.
# Pin builds to the image's compiler so the recorded version is reproducible.
ENV PATH=/usr/local/cargo/bin:$PATH RUSTUP_TOOLCHAIN=1.99.0
RUN rustup target add i686-unknown-linux-gnu i686-unknown-linux-musl
