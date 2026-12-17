"""Experiment 3's listener on the Mac: TCP and UDP on 0.0.0.0:9999, one line per arrival."""

import socket
import sys
import threading
import time

LOG = sys.argv[1]


def note(kind: str, peer: tuple, data: bytes) -> None:
    with open(LOG, "a") as f:
        f.write(f"{time.strftime('%H:%M:%S')} {kind} from {peer[0]}:{peer[1]} {data[:40]!r}\n")


def tcp() -> None:
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.bind(("0.0.0.0", 9999))
    s.listen(16)
    while True:
        c, peer = s.accept()
        c.settimeout(2)
        try:
            data = c.recv(64)
        except OSError:
            data = b""
        note("tcp", peer, data)
        c.close()


def udp() -> None:
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("0.0.0.0", 9999))
    while True:
        data, peer = s.recvfrom(256)
        note("udp", peer, data)


threading.Thread(target=tcp, daemon=True).start()
udp()
