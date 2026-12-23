# Linux builder for the browser guest spike. Run with --platform linux/amd64.
# Keep this separate from the release-image Dockerfiles: it is a developer build
# environment, not part of the host runtime.
FROM rust:1.99.0-bookworm

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        bc bison bzip2 cpio file flex gcc-i686-linux-gnu gperf git libc6-dev-i386-cross \
        libncurses-dev libssl-dev make meson ninja-build perl pkg-config python3 \
        qemu-system-x86 rsync unzip wget xz-utils zopfli \
    && rm -rf /var/lib/apt/lists/*

# Pin the Web asset minifier used by crates/nxa-server/build.rs.
RUN wget -q https://registry.npmjs.org/@esbuild/linux-x64/-/linux-x64-0.28.2.tgz -O /tmp/esbuild.tgz \
    && echo "9573bb2233aab0f9ea7647d5cca9726113cc1768de61d66b17267f4db84488f6  /tmp/esbuild.tgz" | sha256sum -c - \
    && mkdir -p /usr/local/lib/esbuild \
    && tar -xzf /tmp/esbuild.tgz --strip-components=1 -C /usr/local/lib/esbuild \
    && ln -s ../lib/esbuild/bin/esbuild /usr/local/bin/esbuild \
    && rm /tmp/esbuild.tgz \
    && test "$(esbuild --version)" = 0.28.2

# rust-toolchain.toml asks for `stable`, which may be newer than the image.
# Pin builds to the image's compiler so the recorded version is reproducible.
ENV PATH=/usr/local/cargo/bin:$PATH RUSTUP_TOOLCHAIN=1.99.0 NXA_ESBUILD=/usr/local/bin/esbuild
RUN rustup target add i686-unknown-linux-gnu i686-unknown-linux-musl
