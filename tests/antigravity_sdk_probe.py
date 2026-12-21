"""Run the official SDK's MCP transport against a deterministic loopback peer.

Only the fixture's read-only skills tool is exposed. The peer is a fixed two-
response HTTP state machine. There is no model, API key, cloud or user account.
"""

import asyncio
import http.server
import json
import re
import threading
from importlib.metadata import version
from pathlib import Path

from google.antigravity import Agent, LocalOpenAIAgentConfig, types

evidence = {"version": version("google-antigravity"), "skillRead": False}
observed = []


class Replay(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        names = [
            t["function"]["name"]
            for t in data.get("tools", [])
            if t.get("type") == "function"
        ]
        observed.append(names)
        if len(observed) > 3:
            self.send_error(400)
            return
        message = {"role": "assistant"}
        finish = "stop"
        if len(observed) == 1 and (
            matches := [
                n for n in names if "link" in n.lower() and "skills" in n.lower()
            ]
        ):
            fn = {
                "name": matches[0],
                "arguments": json.dumps({"key": "standalone/runbook"}),
            }
            message["tool_calls"] = [
                {"id": "call_runbook", "type": "function", "function": fn}
            ]
            finish = "tool_calls"
        else:
            raw = json.dumps(data.get("messages", []))
            if "Client receipt work" in raw and (
                digest := re.search(
                    r"revision[^a-z0-9]{1,28}(sha256:[a-f0-9]{64})", raw
                )
            ):
                evidence.update(skillRead=True, revision=digest.group(1))
            message["content"] = "Complete"
        packet = {
            "id": "chatcmpl-link",
            "created": 1,
            "model": "local",
            "object": "chat.completion",
        }
        self.send_response(200)
        if data.get("stream"):
            packet["object"] = "chat.completion.chunk"
            if "tool_calls" in message:
                message["tool_calls"][0]["index"] = 0
            records = [
                {
                    **packet,
                    "choices": [{"index": 0, "delta": delta, "finish_reason": reason}],
                }
                for delta, reason in [(message, None), ({}, finish)]
            ]
            body = (
                "".join("data: " + json.dumps(p) + "\n\n" for p in records)
                + "data: [DONE]\n\n"
            ).encode()
            self.send_header("Content-Type", "text/event-stream")
        else:
            packet["choices"] = [
                {"index": 0, "message": message, "finish_reason": finish}
            ]
            body = json.dumps(packet).encode()
            self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


async def check():
    home = Path.home()
    entry = json.loads((home / ".gemini/config/mcp_config.json").read_text())[
        "mcpServers"
    ]["link"]
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Replay) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        cfg = LocalOpenAIAgentConfig(
            model="local",
            base_url=f"http://127.0.0.1:{server.server_port}/v1",
            workspaces=[str(Path.cwd())],
            app_data_dir=str(home / "sdk"),
            save_dir=str(home / "recordings"),
            capabilities=types.CapabilitiesConfig(
                enabled_tools=[], enable_subagents=False
            ),
            mcp_servers=[
                types.McpStdioServer(
                    name="link",
                    command=entry["command"],
                    args=entry["args"],
                    force_all_tools_eager=True,
                    enabled_tools=["skills"],
                )
            ],
        )
        try:
            async with Agent(cfg) as client:
                async with asyncio.timeout(28):
                    reply = await client.chat("Link protocol fixture")
                    async for _ in reply:
                        pass
        finally:
            server.shutdown()
    assert evidence["skillRead"], observed
    print(json.dumps(evidence))


asyncio.run(check())
