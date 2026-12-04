#!/usr/bin/env bash
# The first run (docs/first-run.md): an MCP server an agent adds in one
# command, whose tools are WebAssembly modules run by a worker that holds no
# credentials.
#
#   claude mcp add argix -- docker run -i --rm --network none <image> mcp
#
# It starts a message bus, the reference controller (worker-identity posture)
# and one worker, then serves MCP on stdin and stdout until the client goes
# away. stdout is the protocol's: everything this script and the three
# processes say goes to log files, and only a failure to start is written to
# stderr.
#
# From a checkout, with the binaries built (`cargo build --workspace --bin
# worker --bin argix-reference-controller`) and the two tool modules compiled,
# it is run with ARGIX_DEMO_* and ARGIX_FIRST_RUN_* naming them, as
# scripts/tests/first-run-mcp-test.sh does.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CTL_BIN="${ARGIX_DEMO_CONTROLLER_BIN:?ARGIX_DEMO_CONTROLLER_BIN names the reference controller}"
WRK_BIN="${ARGIX_DEMO_WORKER_BIN:?ARGIX_DEMO_WORKER_BIN names the worker}"
NATS_BIN="${ARGIX_DEMO_NATS_SERVER:-nats-server}"
SECRET_WASM="${ARGIX_FIRST_RUN_USE_SECRET_WASM:?ARGIX_FIRST_RUN_USE_SECRET_WASM names use-secret.wasm}"
FETCH_WASM="${ARGIX_FIRST_RUN_FETCH_URL_WASM:?ARGIX_FIRST_RUN_FETCH_URL_WASM names fetch-url.wasm}"
TOOLS="${ARGIX_FIRST_RUN_TOOLS:-$REPO_ROOT/scripts/demo/first-run/tools.json}"
BOOT_TIMEOUT="${ARGIX_DEMO_BOOT_TIMEOUT:-120}"

umask 077
RUN="$(mktemp -d "${TMPDIR:-/tmp}/argix-first-run.XXXXXX")"
mkdir -p "$RUN/logs" "$RUN/keys" "$RUN/control"
LOGS="$RUN/logs"
READY="$RUN/ready"
PIDS=()

stop_all() {
    local pid
    for pid in ${PIDS[@]+"${PIDS[@]}"}; do kill "$pid" 2>/dev/null || true; done
    for pid in ${PIDS[@]+"${PIDS[@]}"}; do wait "$pid" 2>/dev/null || true; done
    if [ "${ARGIX_FIRST_RUN_KEEP:-0}" = 1 ]; then
        printf 'argix first run: kept %s\n' "$RUN" >&2
    else
        rm -rf "$RUN"
    fi
}
trap stop_all EXIT
fail() { # fail <message> <log>: say why on stderr, the one place a client shows it
    printf 'argix first run: %s\n' "$1" >&2
    [ -n "${2:-}" ] && [ -f "$2" ] && tail -n 20 "$2" >&2
    exit 1
}

for bin in "$CTL_BIN" "$WRK_BIN"; do [ -x "$bin" ] || fail "$bin is not an executable"; done
command -v "$NATS_BIN" >/dev/null 2>&1 || fail "no nats-server on PATH"
cp "$SECRET_WASM" "$RUN/use-secret.wasm"
cp "$FETCH_WASM" "$RUN/fetch-url.wasm"

free_port() { python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])'; }
hex32() { od -An -tx1 -N32 /dev/urandom | tr -d ' \n'; }
NATS_PORT="$(free_port)"; METRICS_PORT="$(free_port)"
NATS_CTL_PASSWORD="$(bash "$REPO_ROOT/scripts/nats-password.sh")"
NATS_WRK_PASSWORD="$(bash "$REPO_ROOT/scripts/nats-password.sh")"
printf '%s\n' "$NATS_CTL_PASSWORD" >"$RUN/keys/nats-controller.password"
hex32 >"$RUN/keys/worker-shared.key"
AOT_KEY="$(hex32)"; METRICS_TOKEN="$(hex32)"

# The two stored secrets. Only demo/greeting is granted, to one module.
jq -n --arg g "$(hex32)" --arg a "$(hex32)" \
    '{"demo/greeting": $g, "demo/admin_token": $a}' >"$RUN/secrets.json"
jq -n '{
    posture: "worker-identity",
    secrets_file: "secrets.json",
    actors: [{ name: "visitor", max_llm_tier: "tier1", egress_scope: "public", max_write_ceiling: "readonly" }],
    modules: [
        { name: "use-secret", wasm: "use-secret.wasm", capability_world: "secrets-node",
          allowed_hosts: [], allowed_methods: [], allowed_secrets: ["demo/greeting"],
          max_fuel: 50000000, timeout_secs: 20 },
        { name: "fetch-url", wasm: "fetch-url.wasm", capability_world: "http-node",
          allowed_hosts: ["example.com"], allowed_methods: ["GET"], allowed_secrets: [],
          max_fuel: 50000000, timeout_secs: 20 }
    ]
}' >"$RUN/controller.json"

"$CTL_BIN" keygen --out-dir "$RUN/keys/w" --worker-id first-run-worker >"$LOGS/keygen.log" 2>&1 \
    || fail "keygen failed" "$LOGS/keygen.log"

# The bus.
(
    cd "$REPO_ROOT/deploy/nats" && exec env -i PATH="$PATH" HOME="$HOME" \
        NATS_USER=talos-controller NATS_PASSWORD="$NATS_CTL_PASSWORD" \
        NATS_WORKER_USER=talos-worker NATS_WORKER_PASSWORD="$NATS_WRK_PASSWORD" \
        "$NATS_BIN" -a 127.0.0.1 -p "$NATS_PORT" -c nats-shared-worker.conf
) </dev/null >"$LOGS/nats.log" 2>&1 &
PIDS+=("$!")

# The controller, which waits for the bus itself.
(
    deadline=$(( $(date +%s) + 20 ))
    until grep -q "Server is ready" "$LOGS/nats.log" 2>/dev/null; do
        [ "$(date +%s)" -lt "$deadline" ] || exit 1
        sleep 0.2
    done
    cd "$RUN" && exec env -i PATH="$PATH" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" \
        RUST_ENV=development RUST_LOG="${ARGIX_DEMO_RUST_LOG:-info}" \
        NATS_URL="nats://127.0.0.1:${NATS_PORT}" NATS_USER=talos-controller \
        NATS_PASSWORD_FILE="$RUN/keys/nats-controller.password" \
        ARGIX_CONTROLLER_SIGNING_KEY_FILE="$RUN/keys/w/controller.key" \
        ARGIX_WORKER_PUBLIC_KEYS="first-run-worker=$(cat "$RUN/keys/w/worker.pub")" \
        "$CTL_BIN" serve --config "$RUN/controller.json" --control-dir "$RUN/control"
) </dev/null >"$LOGS/controller.log" 2>&1 &
PIDS+=("$!")

# The worker, sealed to that controller.
(
    deadline=$(( $(date +%s) + 20 ))
    until grep -q "Server is ready" "$LOGS/nats.log" 2>/dev/null; do
        [ "$(date +%s)" -lt "$deadline" ] || exit 1
        sleep 0.2
    done
    cd "$RUN" && exec env -i PATH="$PATH" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" \
        RUST_ENV=development RUST_LOG="${ARGIX_DEMO_RUST_LOG:-info}" \
        NATS_URL="nats://127.0.0.1:${NATS_PORT}" NATS_USER=talos-worker NATS_PASSWORD="$NATS_WRK_PASSWORD" \
        WORKER_SHARED_KEY="$(cat "$RUN/keys/worker-shared.key")" ARGIX_AOT_HMAC_KEY="$AOT_KEY" \
        ARGIX_WRITE_CEILING_ENFORCED=1 ARGIX_DISABLE_POOLING=true \
        METRICS_PORT="$METRICS_PORT" METRICS_AUTH_TOKENS="$METRICS_TOKEN" \
        ARGIX_WORKER_ID=first-run-worker ARGIX_WORKER_SIGNING_KEY_FILE="$RUN/keys/w/worker.key" \
        ARGIX_CONTROLLER_PUBLIC_KEY="$(cat "$RUN/keys/w/controller.pub")" \
        ARGIX_ENVELOPE_SEALING=required ARGIX_DISPATCH_REQUIRE_ED25519=1 \
        "$WRK_BIN"
) </dev/null >"$LOGS/worker.log" 2>&1 &
PIDS+=("$!")

# Ready once the controller answers and the worker has joined the job queue.
# The MCP front answers the client at once and holds a tool call until then.
(
    deadline=$(( $(date +%s) + BOOT_TIMEOUT ))
    until "$CTL_BIN" status --control-dir "$RUN/control" >/dev/null 2>&1 \
        && grep -q "Subscribed to 'talos.jobs' queue" "$LOGS/worker.log" 2>/dev/null; do
        [ "$(date +%s)" -lt "$deadline" ] || { printf 'not ready in %ss\n' "$BOOT_TIMEOUT" >"$LOGS/ready.log"; exit 1; }
        sleep 0.3
    done
    : >"$READY"
) </dev/null >/dev/null 2>&1 &
PIDS+=("$!")

# The front: stdin and stdout are the client's.
"$CTL_BIN" mcp --tools "$TOOLS" --control-dir "$RUN/control" --ready-file "$READY" 2>"$LOGS/mcp.log" \
    || fail "the MCP front stopped" "$LOGS/mcp.log"
