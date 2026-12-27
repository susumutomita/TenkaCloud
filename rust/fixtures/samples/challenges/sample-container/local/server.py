"""A door that opens to anybody who knocks (8080), and what checks the answer (8081)."""

import hashlib
import json
import os
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

FLAG = f"TC{{{hashlib.sha256(os.environ['FLAG_SEED'].encode()).hexdigest()[:20]}}}"


class Handler(BaseHTTPRequestHandler):
    def answer(self, status, body, kind="application/json"):
        body = body.encode()
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def received(self):
        return json.loads(self.rfile.read(int(self.headers["content-length"])))


class Door(Handler):
    def do_GET(self):
        self.answer(200, "<!doctype html><title>Sample door</title>", "text/html; charset=utf-8")

    def do_POST(self):
        opened = self.path == "/door" and self.received() == {"knock": True}
        self.answer(200 if opened else 404, json.dumps({"flag": FLAG} if opened else {}))


class Verify(Handler):
    def do_POST(self):
        correct = str(self.received()["submission"]).strip() == FLAG
        self.answer(200, json.dumps({"correct": correct, "message": "Right." if correct else "Wrong."}))


threading.Thread(target=ThreadingHTTPServer(("", 8081), Verify).serve_forever).start()
ThreadingHTTPServer(("", 8080), Door).serve_forever()
