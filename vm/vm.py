"""Talks to the VM from inside the QEMU container. See vm.sh."""
import base64, json, socket, sys, time


def connect(path):
    s = socket.socket(socket.AF_UNIX)
    s.connect(path)
    return s


def qmp(*commands):
    s = connect("/w/qmp.sock")
    f = s.makefile("rb")
    f.readline()
    for name, arguments in [("qmp_capabilities", {}), *commands]:
        s.sendall(json.dumps({"execute": name, "arguments": arguments}).encode() + b"\n")
        while True:
            reply = json.loads(f.readline())
            if "error" in reply:
                sys.exit(f"{name}: {reply['error']['desc']}")
            if "return" in reply:
                break
        time.sleep(0.06)


def key(names):
    """Such as shift-a, or ret:2400 to hold it for 2.4 seconds."""
    names, _, held = names.partition(":")
    keys = [{"type": "qcode", "data": k} for k in names.split("-")]
    return "send-key", {"keys": keys, "hold-time": int(held or 40)}


def run(script, seconds):
    """Runs the script and leaves with its exit status. A line can only be 4096 bytes, so it goes in pieces.
    The ISO has no base64 or timeout."""
    s = connect("/w/guest.sock")
    n = str(time.time_ns())
    data = base64.b64encode(script).decode()
    s.sendall(b"stty -echo cols 250; : > /run/job.b64\r")
    for i in range(0, len(data), 3000):
        s.sendall(f"echo {data[i:i + 3000]} >> /run/job.b64\r".encode())
        time.sleep(0.05)
    s.sendall(
        f"printf '\\nB%s\\n' {n}; python3 -c 'import base64; open(\"/run/job.sh\", \"wb\").write(base64.b64decode(open(\"/run/job.b64\").read()))'; "
        f"bash /run/job.sh </dev/null 2>&1; printf '\\nE%s %s\\n' {n} $?\r".encode()
    )
    s.settimeout(seconds + 10)
    out, begin, end = b"", f"\nB{n}\n".encode(), f"\nE{n} ".encode()
    while end not in out or not out.split(end)[1].endswith(b"\n") and b"\n" not in out.split(end)[1]:
        out = (out + s.recv(65536)).replace(b"\r", b"")
    body, status = out.split(begin)[-1].split(end)
    sys.stdout.buffer.write(body + b"\n")
    sys.exit(int(status.split()[0]))


def touch(kind, x=0, y=0):
    """A finger at a place on the screen, in pixels of 1920 by 1080."""
    def event(kind, axis="x", value=0):
        finger = -1 if kind == "end" else 1
        return {"type": "mtt", "data": {"type": kind, "slot": 0, "tracking-id": finger, "axis": axis, "value": value}}

    events = [event(kind)]
    if kind == "begin":
        events += [event("data", "x", x * 32767 // 1920), event("data", "y", y * 32767 // 1080)]
    return "input-send-event", {"events": events}


plain = {" ": "spc", "-": "minus", "/": "slash", ".": "dot"}
command, *args = sys.argv[1:]
if command == "run":
    run(sys.stdin.buffer.read(), int(args[0]))
elif command == "shot":
    qmp(("screendump", {"filename": f"/w/{args[0]}.png", "format": "png"}))
elif command == "key":
    qmp(*map(key, args))
elif command == "type":
    qmp(*[key(plain.get(c, f"shift-{c.lower()}" if c.isupper() else c)) for c in args[0]])
elif command in ("tap", "hold"):
    # tap X Y..., or hold X Y SECONDS
    if command == "hold":
        points, seconds = [args[:2]], float(args[2])
    else:
        points, seconds = list(zip(args[::2], args[1::2])), 0.05
    for x, y in points:
        qmp(touch("begin", int(x), int(y)))
        time.sleep(seconds)
        qmp(touch("end"))
        time.sleep(0.15)
elif command == "quit":
    qmp(("quit", {}))
