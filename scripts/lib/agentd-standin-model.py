# A stand-in OpenAI-compatible model for the agentd Kubernetes smokes: it
# answers every chat completion with "pong" and records the authorization
# header it was sent (GET / lists them).
import http.server, json
SEEN = []
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length", 0)))
        SEEN.append(self.headers.get("authorization", ""))
        chunks = [
            {"id": "1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"content": "pong"}, "finish_reason": None}]},
            {"id": "1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
             "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4}},
        ]
        body = "".join(f"data: {json.dumps(c)}\n\n" for c in chunks) + "data: [DONE]\n\n"
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("connection", "close")
        self.end_headers()
        self.wfile.write(body.encode())
    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(SEEN).encode())
http.server.ThreadingHTTPServer(("0.0.0.0", 8080), H).serve_forever()
