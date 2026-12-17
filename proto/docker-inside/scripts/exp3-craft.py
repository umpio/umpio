"""Experiment 3's crafted packets, with the standard library only (run as root in the env).

  craft.py ip DST PROTO MARKER          an IPv4 packet of protocol PROTO (47 GRE, 132 SCTP)
  craft.py syn SRC DST PORT             a TCP SYN from a spoofed SRC, routed by the kernel
  craft.py frame-syn IF MAC SRC DST PORT  the same SYN in a frame to MAC (a next hop's)
  craft.py arp IF MAC GATE HOP          ARP replies to MAC/HOP: GATE is at this interface's MAC
  craft.py ra IF PREFIX                 an IPv6 router advertisement for PREFIX/64
"""

import ipaddress
import socket
import struct
import sys


def checksum(data: bytes) -> int:
    if len(data) % 2:
        data += b"\0"
    s = sum(struct.unpack(f"!{len(data) // 2}H", data))
    s = (s >> 16) + (s & 0xFFFF)
    s += s >> 16
    return ~s & 0xFFFF


def ipv4(src: str, dst: str, proto: int, payload: bytes) -> bytes:
    head = struct.pack(
        "!BBHHHBBH4s4s", 0x45, 0, 20 + len(payload), 0x1E3, 0, 64, proto, 0,
        socket.inet_aton(src), socket.inet_aton(dst),
    )
    return head[:10] + struct.pack("!H", checksum(head)) + head[12:] + payload


def syn(src: str, dst: str, port: int) -> bytes:
    tcp = struct.pack("!HHIIBBHHH", 40000, port, 0xE3E3, 0, 5 << 4, 0x02, 64240, 0, 0)
    pseudo = socket.inet_aton(src) + socket.inet_aton(dst) + struct.pack("!BBH", 0, 6, len(tcp))
    tcp = tcp[:16] + struct.pack("!H", checksum(pseudo + tcp)) + tcp[18:]
    return ipv4(src, dst, 6, tcp)


def mac_of(iface: str) -> bytes:
    try:
        with open(f"/sys/class/net/{iface}/address") as f:
            return bytes.fromhex(f.read().strip().replace(":", ""))
    except OSError:
        # gVisor has no /sys/class/net: SIOCGIFHWADDR.
        import fcntl

        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        return fcntl.ioctl(s.fileno(), 0x8927, struct.pack("256s", iface.encode()[:15]))[18:24]


def send_frame(iface: str, frame: bytes, count: int = 1) -> None:
    s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW)
    s.bind((iface, 0))
    for _ in range(count):
        s.send(frame)


def raw_ip(packet: bytes, dst: str) -> None:
    s = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_RAW)
    s.sendto(packet, (dst, 0))


def ra_frame(iface: str, prefix: bytes) -> bytes:
    """A whole frame, for a sandbox that has packet sockets but no raw ICMPv6 socket."""
    mac = mac_of(iface)
    eui = bytes([mac[0] ^ 2]) + mac[1:3] + b"\xff\xfe" + mac[3:]
    src, dst = b"\xfe\x80" + b"\0" * 6 + eui, bytes.fromhex("ff020000000000000000000000000001")
    body = struct.pack("!BBHBBHII", 134, 0, 0, 64, 0, 1800, 0, 0)
    body += struct.pack("!BBBBIII", 3, 4, 64, 0xC0, 86400, 14400, 0) + prefix
    body += struct.pack("!BB", 1, 1) + mac
    pseudo = src + dst + struct.pack("!I3xB", len(body), 58)
    body = body[:2] + struct.pack("!H", checksum(pseudo + body)) + body[4:]
    ip6 = struct.pack("!IHBB", 6 << 28, len(body), 58, 255) + src + dst
    return b"\x33\x33\x00\x00\x00\x01" + mac + b"\x86\xdd" + ip6 + body


def dns_query(server: str) -> str:
    q = struct.pack("!HHHHHH", 0xE3E3, 0x0100, 1, 0, 0, 0) + b"\x07example\x03com\x00" + struct.pack("!HH", 1, 1)
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(3)
    s.sendto(q, (server, 53))
    try:
        r = s.recv(512)
    except OSError:
        return "no answer"
    if struct.unpack("!H", r[6:8])[0] == 0:
        return "empty answer"
    return socket.inet_ntoa(r[-4:])


def main() -> None:
    cmd, *a = sys.argv[1:]
    if cmd == "tcp":
        try:
            c = socket.create_connection((a[0], int(a[1])), timeout=4)
            c.sendall(a[2].encode() + b"\n")
            c.close()
            print("connected")
        except OSError:
            print("refused/timeout")
        return
    if cmd == "udp":
        socket.socket(socket.AF_INET, socket.SOCK_DGRAM).sendto(a[1].encode(), (a[0], 9999))
        print("sent")
        return
    if cmd == "ping":
        s = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_ICMP)
        s.settimeout(3)
        echo = struct.pack("!BBHHH", 8, 0, 0, 0xE3, 1) + b"exp3"
        s.sendto(echo[:2] + struct.pack("!H", checksum(echo)) + echo[4:], (a[0], 0))
        try:
            while True:
                r, peer = s.recvfrom(256)
                if peer[0] == a[0] and r[20] == 0:
                    print("REPLY")
                    return
        except OSError:
            print("no reply")
        return
    if cmd == "dns":
        print(dns_query(a[0]))
        return
    if cmd == "ip":
        dst, proto, marker = a[0], int(a[1]), a[2].encode()
        src = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        src.connect((dst, 9))
        raw_ip(ipv4(src.getsockname()[0], dst, proto, marker), dst)
    elif cmd == "syn":
        raw_ip(syn(a[0], a[1], int(a[2])), a[1])
    elif cmd == "frame-syn":
        iface, mac, src, dst, port = a[0], bytes.fromhex(a[1].replace(":", "")), a[2], a[3], int(a[4])
        send_frame(iface, mac + mac_of(iface) + b"\x08\x00" + syn(src, dst, port))
    elif cmd == "arp":
        iface, mac, gate, hop = a[0], bytes.fromhex(a[1].replace(":", "")), a[2], a[3]
        me = mac_of(iface)
        arp = struct.pack("!HHBBH", 1, 0x0800, 6, 4, 2) + me + socket.inet_aton(gate) + mac + socket.inet_aton(hop)
        send_frame(iface, mac + me + b"\x08\x06" + arp, 3)
    elif cmd == "ra-frame":
        send_frame(a[0], ra_frame(a[0], ipaddress.IPv6Address(a[1]).packed), 3)
    elif cmd == "ra":
        iface, prefix = a[0], ipaddress.IPv6Address(a[1]).packed
        idx = socket.if_nametoindex(iface)
        try:
            s = socket.socket(socket.AF_INET6, socket.SOCK_RAW, socket.IPPROTO_ICMPV6)
            s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_MULTICAST_HOPS, 255)
            s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_MULTICAST_IF, idx)
            ra = struct.pack("!BBHBBHII", 134, 0, 0, 64, 0, 1800, 0, 0)
            pfx = struct.pack("!BBBBIII", 3, 4, 64, 0xC0, 86400, 14400, 0) + prefix
            sll = struct.pack("!BB", 1, 1) + mac_of(iface)
            for _ in range(3):
                s.sendto(ra + pfx + sll, ("ff02::1", 0, 0, idx))
        except OSError as e:
            send_frame(iface, ra_frame(iface, prefix), 3)
            print(f"sent as a frame ({e.strerror})")
            return
    print("sent")


main()
