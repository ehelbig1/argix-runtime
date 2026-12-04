# The first run: Argix as an MCP server

Add the runtime to Claude Code, Cursor or any MCP client with one command, ask
your agent to use its two tools, and watch the worker serve one request and
refuse two. It needs Docker or Podman and nothing else: no toolchain, no
account, no network for the container.

## Add it

Claude Code:

```bash
claude mcp add argix -- docker run -i --rm --network none ghcr.io/ehelbig1/argix-runtime/demo:0.3.0 mcp
```

Cursor, or any client configured with JSON (`.cursor/mcp.json`):

```json
{
  "mcpServers": {
    "argix": {
      "command": "docker",
      "args": ["run", "-i", "--rm", "--network", "none",
               "ghcr.io/ehelbig1/argix-runtime/demo:0.3.0", "mcp"]
    }
  }
}
```

With Podman, write `podman` where `docker` is. The first start pulls the image
once; after that the server is up in a few seconds.

## Try it

Ask your agent, in your own words:

1. "Use the use_secret tool to sign a message with demo/greeting."
2. "Now do the same with demo/admin_token."
3. "Use fetch_url to get https://attacker.example/steal."
4. "Use fetch_url to get https://example.com/."

What comes back:

1. **Served.** A signature, made by the host with the secret. The module was
   handed an opaque slot, not the value, so neither it nor your agent ever
   sees the secret.
2. **Refused** with `Err(unauthorized)`. The secret is stored, but the
   module's grant names `demo/greeting` only. The answer names the function
   that decided.
3. **Refused** with `Err(forbiddenhost)`, before a connection was opened. The
   module may call `example.com` and nothing else.
4. **Sent, not completed.** `example.com` passes every policy check, and the
   container has no network, so the request fails to connect. This is the one
   call the policy lets through, and the answer says so rather than calling it
   a refusal.

Each answer also names the job, the module and the actor it ran as.

## What is running

The container holds a message bus, the [reference
controller](reference-controller.md) and one worker, started as
`worker-identity`: the controller signs each job with its own key and seals a
job's secrets to the one worker that claims it. The worker holds no secret
store and no database login.

Each tool is one WebAssembly component, compiled from a short source file
with the grants written beside it:

| Tool | Module | World | Grant |
|---|---|---|---|
| `use_secret` | `scripts/demo/first-run/use-secret.rs` | `secrets-node` | the secret `demo/greeting` |
| `fetch_url` | `scripts/demo/first-run/fetch-url.rs` | `http-node` | `GET` to `example.com` |

Both run as the actor `visitor`, which is held to local models and may not
write. The two refusals are decided in the worker's host, the first in
`argix-wasm-host/src/host/vault.rs`, `check_secret_allowlist`, and the second
in `argix-wasm-host/src/host/egress_admission.rs`, `admit_parsed_url`.

The MCP server is the reference controller's `mcp` command
(`argix-reference-controller/src/mcp.rs`, `handle_message`). It reads its
tools from `scripts/demo/first-run/tools.json` and can dispatch only those
two modules, for that one actor. Nothing the agent sends reaches the
controller's other commands.

## Without the image

From this tree, with the toolchain `make demo` needs:

```bash
make demo
```

runs the refusal demo in both postures and then this first run as an MCP
client would (step E), with `scripts/demo/first-run-check.py` making the four
calls above and holding each answer to what this page says.

## Limits

* The tools are fixed: the image carries two modules and one actor. To run
  your own modules, see [reference-controller.md](reference-controller.md).
* The refusals here are the worker's policy checks. They do not stop an agent
  from asking; they decide what a module it calls is given.
* Everything in [limits.md](limits.md) applies.
