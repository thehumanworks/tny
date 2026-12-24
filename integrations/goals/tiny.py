"""Tiny goals v1 client for a trusted local application or backend."""

import json
import socket
import uuid


class Tiny:
    def __init__(self, path, timeout=10):
        self.path = str(path)
        self.timeout = timeout

    def request(self, op, **fields):
        message = {"v": 1, "command": {"op": op, **fields}}
        line = json.dumps(message, ensure_ascii=False).encode()
        if len(line) > 65536:
            raise ValueError("request exceeds 64 KiB")
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
            client.settimeout(self.timeout)
            client.connect(self.path)
            client.sendall(line + b"\n")
            with client.makefile("rb") as reply:
                response = json.loads(reply.readline())
        if response.get("v") != 1:
            raise RuntimeError("unsupported Tiny protocol")
        if "error" in response:
            raise ValueError(response["error"])
        return response["result"]

    def add(self, text, *, id=None, every=None, model=None, effort=None):
        """Supply a stable id to safely retry after losing a response."""
        return self.request(
            "add",
            id=uuid.uuid4().hex if id is None else id,
            text=text,
            every=every,
            pins={"model": model, "effort": effort},
        )

    def list(self):
        return self.request("list")

    def show(self, id):
        return self.request("show", id=id)

    def cancel(self, id):
        return self.request("cancel", id=id)

    def resume(self, id, guidance):
        return self.request("resume", id=id, guidance=guidance)
