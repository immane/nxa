ARG RUST_BUILDER_IMAGE=rust:1.99.0-alpine3.23@sha256:42c2519fdf75d9e34cc61a1aaf34b1a684da9bfd65fe5daefef98d92a801b001
ARG WORKLOAD_BASE_IMAGE=alpine:3.23@sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2
FROM ${RUST_BUILDER_IMAGE} AS build

ENV RUSTUP_TOOLCHAIN=1.99.0

WORKDIR /src
COPY . .
RUN cargo build --release --locked \
    -p nxa-container --features container-worker,container-keeper \
    --bin container-worker --bin container-keeper

FROM ${WORKLOAD_BASE_IMAGE}

ARG RUST_BUILDER_IMAGE
ARG WORKLOAD_BASE_IMAGE
ARG TARGETARCH
RUN case "$RUST_BUILDER_IMAGE" in *@sha256:????????????????????????????????????????????????????????????????) ;; *) exit 1 ;; esac \
    && case "$WORKLOAD_BASE_IMAGE" in *@sha256:????????????????????????????????????????????????????????????????) ;; *) exit 1 ;; esac \
    && case "$TARGETARCH" in arm64|amd64) ;; *) exit 1 ;; esac \
    && apk add --no-cache bash=5.3.3-r1 ca-certificates=20261020-r0 \
    && test -x /bin/sh \
    && test -f /etc/ssl/certs/ca-certificates.crt \
    && addgroup -S -g 1000 worker \
    && adduser -S -D -H -u 1000 -G worker -s /bin/sh worker \
    && mkdir -p /workspace /home/worker /tmp \
    && chown 1000:1000 /home/worker /tmp

COPY --from=build /src/target/release/container-worker /usr/local/bin/container-worker
COPY --from=build /src/target/release/container-keeper /usr/local/bin/nxa-keeper

ENV PATH=/usr/local/bin:/usr/bin:/bin \
    HOME=/home/worker \
    TMPDIR=/tmp \
    LC_ALL=C.UTF-8

USER 1000:1000
WORKDIR /workspace
HEALTHCHECK --interval=2s --timeout=1s --retries=3 --start-period=1s CMD ["/bin/bash", "-c", "exec /usr/local/bin/nxa-keeper healthcheck"]
ENTRYPOINT ["/usr/local/bin/nxa-keeper", "run"]
