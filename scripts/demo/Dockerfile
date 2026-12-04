# syntax=docker/dockerfile:1
# The refusal demo in one image: a message bus, the reference controller, one
# worker and the hostile module, already built. Running it needs no toolchain,
# no account and no network:
#
#   docker run --rm --network none <image>                 both postures
#   docker run --rm --network none <image> --posture worker-identity
#   docker run -i --rm --network none <image> mcp          the first run: an MCP server
#
# Built from the workspace root, for the architecture it is built on:
#
#   docker build -f scripts/demo/Dockerfile -t demo .
#
# The run is scripts/reference-controller-demo.sh, the script `make demo`
# runs from a checkout. docs/reference-controller.md says what it shows.

# ══════════════════════════════════════════════════════════════════════════════
# Stage 1: build the three binaries and compile the module
# ══════════════════════════════════════════════════════════════════════════════
# The base image, linker and flags of worker/Dockerfile and
# argix-reference-controller/Dockerfile: the binaries in this image are built
# as the ones in those images are.
FROM rust:1.99@sha256:15ad267e7a4cb2dce5905c90c76765adb6714945c5ea6d7c82673897a5e4067b AS builder

WORKDIR /app/talos

RUN apt-get update && apt-get install -y mold && rm -rf /var/lib/apt/lists/*

# What a module is compiled with, at the version the platform compiles with.
# The registry sources the install fetched are removed in the same step: they
# are not needed again and would stay in the layer.
RUN rustup target add wasm32-wasip2 \
 && cargo install cargo-component --version 0.21.1 --locked \
 && rm -rf /usr/local/cargo/registry

ARG CARGO_PROFILE=docker
ENV CARGO_BUILD_JOBS=8
ENV RUSTFLAGS="-C link-arg=-fuse-ld=mold --cfg rustix_use_libc"

COPY . .

RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/app/talos/target,sharing=locked \
    cargo build --locked --profile "${CARGO_PROFILE}" \
        --bin worker --bin argix-reference-controller --bin argix-e2e-probe 2>&1 && \
    mkdir -p /app/out && \
    cp "target/${CARGO_PROFILE}/worker" "target/${CARGO_PROFILE}/argix-reference-controller" \
       "target/${CARGO_PROFILE}/argix-e2e-probe" /app/out/

# The module goes through the compile path a controller uses
# (argix-compilation), not a build of its own. Its flags are the compile
# path's: the linker flags above are for the host binaries.
#
# The target is added again here, in the tree: rust-toolchain.toml names the
# channel (`1.99`), and where the base image's toolchain is not the one that
# channel resolves to, rustup installs that one on first use, without the
# target added above, and every module fails with "can't find crate for
# `core`".
RUN rustup target add wasm32-wasip2
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/app/talos/target,sharing=locked \
    cargo run --locked --profile "${CARGO_PROFILE}" -p argix-compilation --example compile_module -- \
        scripts/demo/hostile-module.rs agent-node /app/out/hostile.wasm 2>&1 && \
    cargo run --locked --profile "${CARGO_PROFILE}" -p argix-compilation --example compile_module -- \
        scripts/demo/first-run/use-secret.rs secrets-node /app/out/use-secret.wasm 2>&1 && \
    cargo run --locked --profile "${CARGO_PROFILE}" -p argix-compilation --example compile_module -- \
        scripts/demo/first-run/fetch-url.rs http-node /app/out/fetch-url.wasm 2>&1

# ══════════════════════════════════════════════════════════════════════════════
# Stage 2: the message bus
# ══════════════════════════════════════════════════════════════════════════════
# nats-server is one static binary. The image is the one the platform's
# compose files pin.
FROM nats:2.10-alpine@sha256:b83efabe3e7def1e0a4a31ec6e078999bb17c80363f881df35edc70fcb6bb927 AS nats

# ══════════════════════════════════════════════════════════════════════════════
# Stage 3: the image
# ══════════════════════════════════════════════════════════════════════════════
FROM debian:trixie-slim@sha256:d7e12182ce18b85b93007c1dedf31f2d29e01ccf3182cc4017c709b6259bc132

# What the run's script calls: jq, python3 and uuidgen. python3 is the whole
# standard library, not python3-minimal: the judge computes an HMAC, and the
# minimal package has no hmac module. uuid-runtime asks for
# something that can create its system user; named here, the small one is
# taken, and left to apt, the whole of systemd is.
#
# ca-certificates is for the worker: it builds its HTTP client when a job
# starts and will not build one over an empty set of roots, though in this
# image, with no network, it never opens a connection.
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
        ca-certificates jq python3 uuid-runtime systemd-standalone-sysusers \
 && rm -rf /var/lib/apt/lists/*

COPY --from=nats /usr/local/bin/nats-server /usr/local/bin/nats-server
COPY --from=builder /app/out/ /opt/talos/

# The script, what it starts the bus with, and the source files whose lines
# it names when it says where a refusal was decided. The files are named one
# by one, and never as a directory: an image built from a larger tree than
# this one then carries nothing of it. Where this Dockerfile's tests run,
# they hold the list to what the two scripts read.
WORKDIR /talos
COPY scripts/reference-controller-demo.sh scripts/nats-password.sh scripts/
COPY scripts/demo/refusal-judge.sh scripts/demo/hostile-module.rs scripts/demo/mcp-run.sh scripts/demo/
COPY scripts/demo/first-run-check.py scripts/demo/
COPY scripts/demo/first-run/tools.json scripts/demo/first-run/use-secret.rs scripts/demo/first-run/fetch-url.rs scripts/demo/first-run/
COPY deploy/nats/nats-shared-worker.conf deploy/nats/worker-permissions.conf deploy/nats/
COPY argix-reference-controller/src/serve.rs argix-reference-controller/src/
COPY argix-rpc-gates/src/dispatch_binding.rs argix-rpc-gates/src/
COPY worker/src/job_execution.rs worker/src/
COPY argix-wasm-host/src/context.rs argix-wasm-host/src/
COPY argix-wasm-host/src/host/vault.rs argix-wasm-host/src/host/egress_admission.rs \
     argix-wasm-host/src/host/egress.rs argix-wasm-host/src/host/

RUN groupadd -r talos && useradd -r -g talos -u 1000 -d /home/talos talos \
 && mkdir -p /home/talos && chown talos:talos /home/talos
USER talos
ENV HOME=/home/talos
ENV ARGIX_DEMO_CONTROLLER_BIN=/opt/talos/argix-reference-controller \
    ARGIX_DEMO_WORKER_BIN=/opt/talos/worker \
    ARGIX_DEMO_PROBE_BIN=/opt/talos/argix-e2e-probe \
    ARGIX_DEMO_HOSTILE_WASM=/opt/talos/hostile.wasm \
    ARGIX_FIRST_RUN_USE_SECRET_WASM=/opt/talos/use-secret.wasm \
    ARGIX_FIRST_RUN_FETCH_URL_WASM=/opt/talos/fetch-url.wasm

ENTRYPOINT ["bash", "/talos/scripts/reference-controller-demo.sh", "--no-build"]
CMD ["--posture", "both"]
