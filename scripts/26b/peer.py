"""Local 26B fixture. No operator token or workspace access is needed."""

import json
import socket
import sys
from contextlib import closing
from http.client import HTTPConnection


def exchange(listener):
    conn, _ = listener.accept()
    conn.settimeout(3)
    conn.sendall(b"start:1\n")
    with conn.makefile("rb") as stream:
        if stream.read(8) != b"check:1\n":
            raise ValueError("missing callback")
        conn.sendall(b"allow:1\n")
        if stream.read(8) != b"ready:1\n":
            raise ValueError("missing receipt")
    return conn


with socket.socket(socket.AF_UNIX) as listener:
    listener.bind("peer.sock")
    listener.listen(1)
    listener.settimeout(5)
    print("listening", flush=True)
    peer = exchange(listener) if sys.argv[1] == "callback" else None
    with closing(HTTPConnection("127.0.0.1", int(input()), timeout=3)) as client:
        client.request("GET", "/health")
        if json.load(client.getresponse())["status"] != "ok":
            raise ValueError("unhealthy server")
    print("connected", flush=True)
    if peer:
        with peer:
            peer.settimeout(10)
            if peer.recv(1):
                raise ValueError("unexpected frame")
    else:
        sys.stdin.read(1)
