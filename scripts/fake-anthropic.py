#!/usr/bin/env python3
"""Loopback fake of the Anthropic Messages API for the memory measurements.

usage: [FAKE_TOOL=1] [FAKE_THINK=SECONDS] [FAKE_ASK=FILE] [FAKE_REPLY=FILE] fake-anthropic.py PORT_FILE HOLD_SECONDS LOG_FILE [STREAM_SECONDS]

With FAKE_THINK, a request that answers a tool streams thinking for that many seconds before its reply.

With FAKE_ASK set to a file that exists, a request that does not answer a tool calls `ask` with that file's JSON
as its input (the file is read on each request, so a drive can change the question between prompts).

Writes its port to PORT_FILE. GET /v1/models lists one model. POST /v1/messages streams one text
delta, then (with STREAM_SECONDS > 0) a ~12-word text delta every 50 ms for that long, then holds the
stream open for HOLD_SECONDS before finishing it. One log line per request.
"""
import http.server, json, os, sys, time

PORT_FILE, HOLD, LOG = sys.argv[1], float(sys.argv[2]), sys.argv[3]
STREAM = float(sys.argv[4]) if len(sys.argv) > 4 else 0.0
TOOL = bool(os.environ.get("FAKE_TOOL"))
ASK = os.environ.get("FAKE_ASK", "")
REPLY = os.environ.get("FAKE_REPLY")
THINK = float(os.environ.get("FAKE_THINK") or 0)
WORDS = "the quick brown fox jumps over the lazy dog while streaming steady text "


def log(line):
    with open(LOG, "a") as f:
        f.write(line + "\n")


def sse(event, data):
    return f"event: {event}\ndata: {json.dumps(data)}\n\n"


def answers_a_tool(body):
    """The request's last message carries a tool result."""
    try:
        last = json.loads(body)["messages"][-1]["content"]
    except (ValueError, KeyError, IndexError, TypeError):
        return False
    return isinstance(last, list) and any(isinstance(b, dict) and b.get("type") == "tool_result" for b in last)


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        log(f"GET {self.path}")
        body = json.dumps({"data": [{"id": "claude-sonnet-5-5", "context_length": 200000, "max_output_tokens": 32000}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        log(f"POST {self.path} {len(body)} bytes key={'yes' if self.headers.get('x-api-key') else 'no'}")
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()

        def chunk(text):
            b = text.encode()
            self.wfile.write(f"{len(b):x}\r\n".encode() + b + b"\r\n")
            self.wfile.flush()

        chunk(sse("message_start", {"type": "message_start", "message": {
            "id": "m", "type": "message", "role": "assistant", "model": "claude-sonnet-5-5", "content": [],
            "stop_reason": None, "stop_sequence": None, "usage": {"input_tokens": 8, "output_tokens": 1}}}))
        chunk(sse("content_block_start", {"type": "content_block_start", "index": 0,
                                          "content_block": {"type": "text", "text": ""}}))
        if ASK and os.path.exists(ASK) and not answers_a_tool(body):
            with open(ASK) as f:
                ask_input = f.read()
            chunk(sse("content_block_delta", {"type": "content_block_delta", "index": 0,
                                              "delta": {"type": "text_delta", "text": "I have a question."}}))
            chunk(sse("content_block_stop", {"type": "content_block_stop", "index": 0}))
            chunk(sse("content_block_start", {"type": "content_block_start", "index": 1, "content_block": {
                "type": "tool_use", "id": "toolu_ask", "name": "ask", "input": {}}}))
            chunk(sse("content_block_delta", {"type": "content_block_delta", "index": 1, "delta": {
                "type": "input_json_delta", "partial_json": ask_input}}))
            chunk(sse("content_block_stop", {"type": "content_block_stop", "index": 1}))
            chunk(sse("message_delta", {"type": "message_delta", "delta": {"stop_reason": "tool_use", "stop_sequence": None},
                                        "usage": {"output_tokens": 3}}))
            chunk(sse("message_stop", {"type": "message_stop"}))
            self.wfile.write(b"0\r\n\r\n")
            return
        if TOOL and not answers_a_tool(body):
            # A reply that says something and then calls bash: what it said comes before the call.
            chunk(sse("content_block_delta", {"type": "content_block_delta", "index": 0,
                                              "delta": {"type": "text_delta", "text": "I will run the command first."}}))
            chunk(sse("content_block_stop", {"type": "content_block_stop", "index": 0}))
            chunk(sse("content_block_start", {"type": "content_block_start", "index": 1, "content_block": {
                "type": "tool_use", "id": "toolu_1", "name": "bash", "input": {}}}))
            chunk(sse("content_block_delta", {"type": "content_block_delta", "index": 1, "delta": {
                "type": "input_json_delta", "partial_json": json.dumps({"command": "sleep 20; echo hi"})}}))
            chunk(sse("content_block_stop", {"type": "content_block_stop", "index": 1}))
            chunk(sse("message_delta", {"type": "message_delta", "delta": {"stop_reason": "tool_use", "stop_sequence": None},
                                        "usage": {"output_tokens": 3}}))
            chunk(sse("message_stop", {"type": "message_stop"}))
            self.wfile.write(b"0\r\n\r\n")
            return
        reply = "pong"
        if REPLY:
            with open(REPLY, encoding="utf-8") as f:
                reply = f.read()
        text = 0
        if THINK and answers_a_tool(body):
            chunk(sse("content_block_stop", {"type": "content_block_stop", "index": 0}))
            chunk(sse("content_block_start", {"type": "content_block_start", "index": 1,
                                              "content_block": {"type": "thinking", "thinking": ""}}))
            end = time.monotonic() + THINK
            while time.monotonic() < end:
                chunk(sse("content_block_delta", {"type": "content_block_delta", "index": 1,
                                                  "delta": {"type": "thinking_delta", "thinking": "considering "}}))
                time.sleep(0.5)
            chunk(sse("content_block_delta", {"type": "content_block_delta", "index": 1,
                                              "delta": {"type": "signature_delta", "signature": "fake"}}))
            chunk(sse("content_block_stop", {"type": "content_block_stop", "index": 1}))
            text = 2
            chunk(sse("content_block_start", {"type": "content_block_start", "index": text,
                                              "content_block": {"type": "text", "text": ""}}))
        chunk(sse("content_block_delta", {"type": "content_block_delta", "index": text,
                                          "delta": {"type": "text_delta", "text": reply}}))
        end = time.monotonic() + STREAM
        while time.monotonic() < end:
            time.sleep(0.05)
            chunk(sse("content_block_delta", {"type": "content_block_delta", "index": text,
                                              "delta": {"type": "text_delta", "text": WORDS}}))
        time.sleep(HOLD)
        chunk(sse("content_block_stop", {"type": "content_block_stop", "index": text}))
        chunk(sse("message_delta", {"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": None},
                                    "usage": {"output_tokens": 3}}))
        chunk(sse("message_stop", {"type": "message_stop"}))
        self.wfile.write(b"0\r\n\r\n")

    def log_message(self, *args):
        pass


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
with open(PORT_FILE, "w") as f:
    f.write(str(server.server_address[1]))
server.serve_forever()
