#!/usr/bin/env python3
"""Minimal polkit-agent-helper-1 protocol server for integration tests."""

import os
import socket
import sys


def read_line(conn):
    data = b""
    while not data.endswith(b"\n"):
        chunk = conn.recv(1)
        if not chunk:
            return None
        data += chunk
    return data[:-1].decode()


def main():
    path = sys.argv[1]
    if os.path.exists(path):
        os.unlink(path)
    server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    server.bind(path)
    server.listen(4)
    print(f"fake helper listening on {path}", file=sys.stderr, flush=True)

    attempts = 0
    while attempts < 3:
        conn, _ = server.accept()
        user = read_line(conn)
        cookie = read_line(conn)
        print(f"fake helper: user={user} cookie={cookie}", file=sys.stderr, flush=True)
        if user is None or cookie is None:
            conn.close()
            continue
        conn.sendall(b"PAM_PROMPT_ECHO_OFF Password: \n")
        response = read_line(conn)
        attempts += 1
        if response == "hunter2":
            conn.sendall(b"SUCCESS\n")
            conn.close()
            break
        conn.sendall(b"FAILURE\n")
        conn.close()

    server.close()
    try:
        os.unlink(path)
    except FileNotFoundError:
        pass


if __name__ == "__main__":
    main()
