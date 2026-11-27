#!/usr/bin/env python3
"""Minimal polkit-agentd UI frontend for integration tests."""

import base64
import json
import os
import socket
import sys


def main():
    path = os.environ["POLKIT_AGENTD_SOCKET"]
    mode = os.environ.get("FAKE_UI_MODE", "auth")
    passwords = os.environ.get("FAKE_UI_PASSWORDS", "hunter2").split(",")
    expected = os.environ.get("FAKE_UI_EXPECT", "success")

    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.connect(path)
    stream = sock.makefile("rwb", buffering=0)

    def send(message):
        stream.write((json.dumps(message) + "\n").encode())

    def recv():
        line = stream.readline()
        if not line:
            return None
        return json.loads(line)

    send(
        {
            "type": "hello",
            "version": 1,
            "pid": os.getpid(),
            "mode": "per_request",
        }
    )
    request = recv()
    print(f"fake ui: request {request}", file=sys.stderr, flush=True)
    if request is None or request.get("type") != "auth_request":
        return 1

    if mode == "cancel":
        send({"type": "cancel", "id": request["id"]})
        done = recv()
        print(f"fake ui: cancelled {done}", file=sys.stderr, flush=True)
        return 0 if done and done.get("result") == "cancelled" else 1

    send(
        {
            "type": "select_identity",
            "id": request["id"],
            "uid": request["identities"][0]["uid"],
        }
    )

    index = 0
    while True:
        message = recv()
        if message is None:
            return 1
        kind = message.get("type")
        print(f"fake ui: {kind} {message}", file=sys.stderr, flush=True)
        if kind == "prompt":
            password = passwords[min(index, len(passwords) - 1)]
            index += 1
            send(
                {
                    "type": "respond",
                    "id": message["id"],
                    "value": base64.b64encode(password.encode()).decode(),
                }
            )
        elif kind in ("info", "error"):
            continue
        elif kind == "done":
            return 0 if message.get("result") == expected else 1


if __name__ == "__main__":
    raise SystemExit(main())
