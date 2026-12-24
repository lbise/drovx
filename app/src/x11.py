"""Run inside the SSH master login, never on the desktop. Linux abstract sockets
disappear with their owner. The explicit unix: transport forbids TCP fallback.
"""
from contextlib import ExitStack
import os
import re
import select
import signal
import socket
import stat
import struct
import subprocess
import sys
import threading
import time


def relay(client, target):
    with client:
        try:
            with socket.create_connection(target, timeout=5) as upstream:
                upstream.settimeout(None)
                while True:
                    for src in select.select([client, upstream], [], [])[0]:
                        data = src.recv(65536)
                        if not data:
                            return
                        (upstream if src is client else client).sendall(data)
        except OSError:
            pass  # A viewer or the SSH connection went away.


def serve(listener, target):
    # EOF on disconnect. Expire even if the network vanished without a FIN.
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        ready = select.select([0, listener], [], [], max(0, deadline - time.monotonic()))[0]
        if 0 in ready:
            if not os.read(0, 4096):
                return
            os.write(1, b".")
            deadline = time.monotonic() + 10
        if listener in ready:
            client, _ = listener.accept()
            _, uid, _ = struct.unpack("iII", client.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
            if uid != os.getuid():
                client.close()
                continue
            threading.Thread(target=relay, args=(client, target), daemon=True).start()


def main(owner):
    display = os.environ.get("DISPLAY", "")
    match = re.fullmatch(r"([^/:\s]+):([0-9]+)\.([0-9]+)", display)
    if not match or match[1] not in ("localhost", socket.gethostname()):
        return
    # Compare with the login shell's initial environment. A profile might
    # restore a different session's localhost display after a refused forward.
    with open(f"/proc/{os.getppid()}/environ", "rb") as environ:
        if b"DISPLAY=" + os.fsencode(display) not in environ.read().split(b"\0"):
            return
    # Reserve exclusive loopback source ports before the master marks the
    # start of the probe. An unrelated connection can't reuse either origin.
    with ExitStack() as stack:
        probes = []
        for family, host in ((socket.AF_INET, "127.0.0.1"), (socket.AF_INET6, "::1")):
            try:
                probe = stack.enter_context(socket.socket(family))
                probe.bind((host, 0))
                probes.append((probe, host))
            except OSError:
                continue
        print("\ndrovx-x11?", flush=True)
        if not select.select([0], [], [], 5)[0] or os.read(0, 1) != b"+":
            return
        # Send no X11 data. Pin the exact address confirmed by this master.
        for probe, host in probes:
            target = (host, 6000 + int(match[2]))
            probe.settimeout(2)
            if probe.connect_ex(target) == 0:
                break
        else:
            return
        print(*probe.getsockname()[:2], flush=True)
        if not select.select([0], [], [], 5)[0] or os.read(0, 1) != b"+":
            return
    number = str(1000000000 + int(owner) % 1000000000)
    alias = "unix:" + number
    directory = "/tmp/drovx-x11-" + owner
    auth = directory + "/auth"

    # Allow the previous master to finish detaching. Never replace another listener.
    with socket.socket(socket.AF_UNIX) as listener:
        for attempt in range(11):
            try:
                listener.bind("\0/tmp/.X11-unix/X" + number)
                break
            except OSError:
                if attempt == 10:
                    raise
                time.sleep(0.1)
        # Binding proves the old relay is gone, even after SIGKILL. Never
        # follow a symlink or reuse a shared or foreign directory.
        try:
            os.mkdir(directory, 0o700)
        except FileExistsError:
            info = os.lstat(directory)
            if info.st_uid != os.getuid() or info.st_mode != (stat.S_IFDIR | 0o700):
                return
            if os.path.lexists(auth):
                old = os.lstat(auth)
                if old.st_uid != os.getuid() or not stat.S_ISREG(old.st_mode):
                    return
                os.unlink(auth)
        try:
            # Snapshot this login's SSH cookie once. Only xauth and this process
            # see it; never pass it as an argument, in a layout, or over stdout.
            # Read without locking: killing a slow reader must not leave
            # lock files on the user's shared authority.
            record = subprocess.check_output(["xauth", "-i", "list", display], timeout=2).split()
            if len(record) != 3 or record[1] != b"MIT-MAGIC-COOKIE-1" or not re.fullmatch(b"[0-9a-fA-F]{32}", record[2]):
                return
            subprocess.run(["xauth", "-i", "-f", auth], input=b"add " + alias.encode() + b" " + b" ".join(record[1:]) + b"\n",
                           stdout=subprocess.DEVNULL, check=True, timeout=2)
            listener.listen()
            print("drovx-x11", alias + "." + match[3], auth, sep="\n", flush=True)
            # If drovx timed out waiting for the report, disable only X11.
            if not select.select([0], [], [], 5)[0]:
                return
            serve(listener, target)
            sys.exit(0)
        finally:
            if os.path.exists(auth):
                os.unlink(auth)
            os.rmdir(directory)


for sig in (signal.SIGHUP, signal.SIGTERM):
    signal.signal(sig, lambda *_: sys.exit(0))
main(sys.argv[1])
sys.exit(1)
