"""Run with a loopback node URL and a private scratch directory.

Read the bound port from `port` and send evidence from `state.json`. The caller
must terminate and wait for this process before removing the directory.
"""

import argparse
import http.client
import ipaddress
import json
import string
import tempfile
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from urllib.parse import urlsplit, urlunsplit

TIMEOUT = 5
BODY_LIMIT = 10 * 1024 * 1024
SEND = "sendTransaction"


def publish(path, text):
    file = tempfile.NamedTemporaryFile(dir=path.parent, mode="w", delete=False)
    temporary = Path(file.name)
    try:
        with file:
            file.write(text + "\n")
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


class Proxy(HTTPServer):
    def __init__(self, upstream, scratch):
        super().__init__(("127.0.0.1", 0), Handler)
        self.host = upstream.hostname
        self.port = upstream.port
        self.target = urlunsplit(("", "", upstream.path or "/", upstream.query, ""))
        self.state_path = scratch / "state.json"
        self.state = {"attempted_sends": 0, "forwarded_sends": 0, "accepted_hash": None}

    def record(self):
        publish(self.state_path, json.dumps(self.state))


class Handler(BaseHTTPRequestHandler):
    def setup(self):
        self.request.settimeout(TIMEOUT)
        super().setup()

    def log_message(self, *_):
        pass

    def do_POST(self):
        lengths = self.headers.get_all("Content-Length", [])
        if (
            len(lengths) != 1
            or not lengths[0].isascii()
            or not lengths[0].isdecimal()
            or len(lengths[0]) > 8
            or "Transfer-Encoding" in self.headers
            or self.headers.get("Content-Encoding", "identity") != "identity"
        ):
            self.send_error(400, "Expected an unencoded JSON-RPC body with a length")
            return
        size = int(lengths[0])
        if size > BODY_LIMIT:
            self.send_error(413)
            return
        body = self.rfile.read(size)
        if len(body) != size:
            self.send_error(400, "Incomplete request")
            return
        try:
            request = json.loads(body)
        except (ValueError, RecursionError):
            self.send_error(400, "Invalid JSON")
            return

        messages = request if isinstance(request, list) else [request]
        sends = sum(isinstance(msg, dict) and msg.get("method") == SEND for msg in messages)
        if sends:
            self.server.state["attempted_sends"] += sends
            self.server.record()
            # A send uses one request so the lost reply affects only that send.
            if isinstance(request, list) or self.server.state["attempted_sends"] != 1:
                self.send_error(502, "Proxy refuses a batch or repeat send")
                return

        headers = {}
        if "Content-Type" in self.headers:
            headers["Content-Type"] = self.headers["Content-Type"]
        node = http.client.HTTPConnection(self.server.host, self.server.port, timeout=TIMEOUT)
        try:
            node.request("POST", self.server.target, body, headers)
            if sends:
                self.server.state["forwarded_sends"] += 1
                self.server.record()
            upstream = node.getresponse()
            reply = upstream.read(BODY_LIMIT + 1)
        except (OSError, http.client.HTTPException):
            self.send_error(502, "Node transport failed")
            return
        finally:
            node.close()
        if len(reply) > BODY_LIMIT:
            self.send_error(502, "Node response exceeded the body limit")
            return

        if sends and 200 <= upstream.status < 300:
            accepted = accepted_hash(request, reply)
            if accepted is not None:
                self.server.state["accepted_hash"] = accepted
                self.server.record()
                self.send_error(502, "Proxy withheld the send acknowledgement")
                return

        self.send_response(upstream.status)
        for name in ("Content-Type", "Content-Encoding"):
            if name in upstream.headers:
                self.send_header(name, upstream.headers[name])
        self.send_header("Content-Length", str(len(reply)))
        self.end_headers()
        self.wfile.write(reply)


def accepted_hash(request, reply):
    try:
        response = json.loads(reply)
    except (ValueError, RecursionError):
        return None
    if (
        isinstance(response, dict)
        and response.get("jsonrpc") == "2.0"
        and "id" in response
        and "id" in request
        and response["id"] == request["id"]
        and "error" not in response
    ):
        result = response.get("result")
        if isinstance(result, str) and len(result) == 64 and all(c in string.hexdigits for c in result):
            return result
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("node_url")
    parser.add_argument("scratch", type=Path)
    args = parser.parse_args()
    try:
        node = urlsplit(args.node_url)
        valid = (
            node.scheme == "http"
            and node.port
            and node.username is None
            and not node.fragment
            and ipaddress.ip_address(node.hostname).is_loopback
        )
    except ValueError:
        valid = False
    if not valid:
        parser.error("node_url must use HTTP with a numeric loopback address and port")
    port_path = args.scratch / "port"
    if not args.scratch.is_dir() or any(
        path.exists() or path.is_symlink() for path in (port_path, args.scratch / "state.json")
    ):
        parser.error("scratch must be a private directory with no existing proxy markers")
    with Proxy(node, args.scratch) as proxy:
        proxy.record()
        publish(port_path, str(proxy.server_port))
        proxy.serve_forever()


if __name__ == "__main__":
    main()
