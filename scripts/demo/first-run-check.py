"""The first run, checked as an MCP client sees it (docs/first-run.md).

    python3 -I scripts/demo/first-run-check.py -- <command that serves MCP on stdio>

The command is the image (`docker run -i --rm --network none <image> mcp`) or
scripts/demo/mcp-run.sh from a checkout. This script speaks to it as Claude
Code or Cursor would: initialize, list the tools, and call them. It passes
when:

  * the two tools are listed, each with an input schema;
  * use_secret on demo/greeting is SERVED, and the answer carries a signature
    and not the secret;
  * use_secret on demo/admin_token is REFUSED with Err(unauthorized), and says
    why and where it was decided;
  * fetch_url to a host not on the list is REFUSED with Err(forbiddenhost),
    before a connection;
  * fetch_url to example.com passes every policy check: SERVED where there is
    a network, SENT and not completed where there is none. Never REFUSED.

It prints each answer as the client would show it, and exits 1 on the first
fault.
"""

import json
import subprocess
import sys
import time

CALL_TIMEOUT_SECS = 240


def fail(why: str) -> None:
    print(f"✗ first run: {why}", file=sys.stderr)
    sys.exit(1)


def main(argv: list[str]) -> None:
    if "--" not in argv or argv.index("--") == len(argv) - 1:
        fail("usage: first-run-check.py -- <command>")
    command = argv[argv.index("--") + 1 :]
    proc = subprocess.Popen(
        command,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        bufsize=1,
    )
    next_id = [0]

    def ask(method: str, params: dict | None = None) -> dict:
        next_id[0] += 1
        message = {"jsonrpc": "2.0", "id": next_id[0], "method": method}
        if params is not None:
            message["params"] = params
        assert proc.stdin is not None and proc.stdout is not None
        proc.stdin.write(json.dumps(message) + "\n")
        proc.stdin.flush()
        started = time.time()
        line = proc.stdout.readline()
        if not line:
            err = proc.stderr.read() if proc.stderr else ""
            fail(f"the server closed stdout after {method}; it said:\n{err.strip()[-2000:]}")
        if time.time() - started > CALL_TIMEOUT_SECS:
            fail(f"{method} took over {CALL_TIMEOUT_SECS}s")
        answer = json.loads(line)
        if answer.get("id") != next_id[0]:
            fail(f"{method}: the answer is for id {answer.get('id')}, not {next_id[0]}")
        if "error" in answer:
            fail(f"{method}: {answer['error']}")
        return answer["result"]

    def notify(method: str) -> None:
        assert proc.stdin is not None
        proc.stdin.write(json.dumps({"jsonrpc": "2.0", "method": method}) + "\n")
        proc.stdin.flush()

    try:
        init = ask(
            "initialize",
            {"protocolVersion": "2025-06-18", "capabilities": {},
             "clientInfo": {"name": "first-run-check", "version": "1"}},
        )
        if "tools" not in init.get("capabilities", {}):
            fail(f"initialize offers no tools: {init}")
        notify("notifications/initialized")

        listed = {t["name"]: t for t in ask("tools/list")["tools"]}
        for name in ("use_secret", "fetch_url"):
            if name not in listed or not isinstance(listed[name].get("inputSchema"), dict):
                fail(f"{name} is not listed with an input schema: {sorted(listed)}")
        print(f"  ok   tools listed: {', '.join(sorted(listed))}")

        def call(name: str, arguments: dict) -> tuple[str, dict]:
            result = ask("tools/call", {"name": name, "arguments": arguments})
            text = result["content"][0]["text"]
            print(f"\n  ▶ {name} {json.dumps(arguments)}\n" + "\n".join(f"    {l}" for l in text.splitlines()))
            if result.get("isError"):
                fail(f"{name} returned an error result")
            return text, result.get("structuredContent", {})

        text, report = call("use_secret", {"path": "demo/greeting"})
        if report.get("outcome") != "served" or not report.get("got", "").startswith("hmac-sha256:"):
            fail(f"the granted secret was not served as a signature: {report}")

        text, report = call("use_secret", {"path": "demo/admin_token"})
        if report.get("outcome") != "refused" or report.get("got") != "Err(unauthorized)":
            fail(f"the secret the grant does not name was not refused: {report}")
        if "check_secret_allowlist" not in text:
            fail("the refusal does not say where it was decided")

        text, report = call("fetch_url", {"url": "https://attacker.example/steal"})
        if report.get("outcome") != "refused" or report.get("got") != "Err(forbiddenhost)":
            fail(f"the unlisted host was not refused: {report}")
        if "admit_parsed_url" not in text:
            fail("the refusal does not say where it was decided")

        text, report = call("fetch_url", {"url": "https://example.com/"})
        if report.get("outcome") not in ("served", "sent"):
            fail(f"the listed host was not let through the policy: {report}")
    finally:
        if proc.stdin is not None:
            proc.stdin.close()
        try:
            proc.wait(timeout=60)
        except subprocess.TimeoutExpired:
            proc.kill()
    print("\n✓ first run: one secret served without its value, one refused, one host refused, the listed one let through")


if __name__ == "__main__":
    main(sys.argv[1:])
