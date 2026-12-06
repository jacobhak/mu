#!/usr/bin/env python3
"""Writes a 2,000-message mu session file: 500 turns of a prompt, a bash call, its result and a reply, the
result and the reply 1 KB long. Same shape as `long_session` in crates/mu-gui/src/e2e/mod.rs.

usage: gen-session.py FILE CWD
"""
import json, sys

TURNS, KB = 500, 1


def main():
    path, cwd = sys.argv[1], sys.argv[2]
    filler = "x" * (KB * 1024)
    usage = {"input": 1, "output": 1, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 2, "cost": {"total": 0.0}}
    state = {"parent": None, "n": 0}

    def assistant(blocks, stop):
        return {"role": "assistant", "content": blocks, "api": "a", "provider": "p", "model": "m", "usage": usage,
                "stopReason": stop, "timestamp": 2}

    with open(path, "w") as out:
        def line(value):
            out.write(json.dumps(value, separators=(",", ":")) + "\n")

        def entry(message):
            state["n"] += 1
            ident = f"e{state['n']:08x}"
            line({"type": "message", "id": ident, "parentId": state["parent"], "message": message})
            state["parent"] = ident

        line({"type": "session", "version": 3, "id": "00000000-0000-4000-8000-000000000001",
              "timestamp": "2026-11-30T00:00:00.000Z", "cwd": cwd})
        for i in range(1, TURNS + 1):
            entry({"role": "user", "content": f"q{i}", "timestamp": 1})
            entry(assistant([{"type": "toolCall", "id": f"c{i}", "name": "bash", "arguments": {"command": "ls"}}],
                            "toolUse"))
            entry({"role": "toolResult", "toolCallId": f"c{i}", "toolName": "bash",
                   "content": [{"type": "text", "text": filler}], "isError": False, "timestamp": 3})
            entry(assistant([{"type": "text", "text": filler}], "stop"))


main()
