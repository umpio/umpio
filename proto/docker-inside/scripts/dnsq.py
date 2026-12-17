import random, socket, struct, sys

RCODES = {0: "NOERROR", 1: "FORMERR", 2: "SERVFAIL", 3: "NXDOMAIN", 5: "REFUSED"}


def query(server, name, qtype):
    qid = random.randrange(65536)
    head = struct.pack(">HHHHHH", qid, 0x0100, 1, 0, 0, 0)
    q = b"".join(bytes([len(p)]) + p.encode() for p in name.split(".")) + b"\0"
    msg = head + q + struct.pack(">HH", qtype, 1)
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(5)
    s.sendto(msg, (server, 53))
    try:
        data, _ = s.recvfrom(4096)
    except socket.timeout:
        return "timeout"
    flags, _, an = struct.unpack(">HHH", data[2:8])
    return f"{RCODES.get(flags & 15, flags & 15)} answers={an}"


for server in sys.argv[1:]:
    for name in ("deb.debian.org", "github.com"):
        for qtype, label in ((1, "A"), (28, "AAAA")):
            print(server, name, label, query(server, name, qtype))
