"""Relay one audio control desk to its owner. No discovery or IP service."""
import argparse
import os
from pathlib import Path
import select
import socket
import struct
import sys

ETHERTYPE = 0x885F
HEADER = 16
LIMIT = 1500
CONTROL, ACK, OFFLINE, ONLINE, WAKE = 0, 0xA0, 0xE0, 0xE1, 0xE2
UNITS = (b"MAINUNIT", b"CNTRL|24")


def address(text):
    try:
        mac = bytes.fromhex(text.replace(":", ""))
    except ValueError:
        mac = b""
    if len(mac) != 6 or mac[:3] != bytes.fromhex("00a07e"):
        raise argparse.ArgumentTypeError("choose the six-byte desk address starting 00:a0:7e")
    return mac


def checked(data):
    """Return one complete frame without Ethernet padding."""
    if len(data) < HEADER:
        return None
    size, checksum = struct.unpack_from(">HH", data)
    if not HEADER <= size <= min(LIMIT, len(data)):
        return None
    if sum(data[HEADER:size]) & 65535 != checksum:
        return None
    return data[:size]


def receive(data, source, interface, desk):
    if source[0] != interface or source[1] != ETHERTYPE or source[4] != desk:
        return None
    frame = checked(data)
    if frame and frame[14] in (CONTROL, ACK, OFFLINE, ONLINE):
        return frame
    return None


def split(buffer):
    """Retain partial stream data only for this connection."""
    while len(buffer) >= 2:
        size = int.from_bytes(buffer[:2], "big")
        if not HEADER <= size <= 316:
            raise ValueError("bad control frame length")
        if len(buffer) < size:
            return
        frame = checked(bytes(buffer[:size]))
        if not frame:
            raise ValueError("bad data checksum")
        kind, count = frame[14:16]
        if kind == CONTROL:
            if count > 48 or (count == 0) != (size == HEADER):
                raise ValueError("invalid desk command count")
        elif kind not in (ACK, WAKE) or size != HEADER or count:
            raise ValueError("unknown desk command")
        del buffer[:size]
        yield frame


def relay(client, port, interface, desk):
    buffer = bytearray()
    announced = False
    client.settimeout(0.2)
    while True:
        ready, _, _ = select.select([client, port], [], [])
        if port in ready:
            data, source = port.recvfrom(LIMIT + 1)
            frame = receive(data, source, interface, desk)
            if frame:
                if frame[14] in (OFFLINE, ONLINE):
                    announced = frame[40:].split(b"\0", 1)[0] in UNITS
                client.sendall(frame)
        if client in ready:
            data = client.recv(4096)
            if not data:
                return
            buffer.extend(data)
            for frame in split(buffer):
                if not announced:
                    raise ValueError("wait for the selected desk to announce itself")
                if port.sendto(frame, (interface, ETHERTYPE, 0, 0, desk)) != len(frame):
                    raise OSError("incomplete desk write")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("interface", help="dedicated wired interface")
    parser.add_argument("desk", type=address, help="desk MAC from the unit label")
    args = parser.parse_args()
    if sys.platform != "linux" or os.geteuid() == 0:
        parser.error("requires a non-root Linux user with provisioned packet access")
    home = Path(os.environ["XDG_RUNTIME_DIR"]).resolve(strict=True)
    info = home.stat()
    if home.is_relative_to("/tmp") or info.st_uid != os.geteuid() or info.st_mode & 0o077:
        parser.error("use a private user runtime directory outside /tmp")
    path = home / "brotools-diginet.sock"
    socket.if_nametoindex(args.interface)
    os.umask(0o077)
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
        server.bind(str(path))
        try:
            server.listen(1)
            print(f"BROTOOLS_DIGINET_SOCKET={path}", flush=True)
            while True:
                client, _ = server.accept()
                with client:
                    uid = struct.unpack("3i", client.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[1]
                    if uid != os.geteuid():
                        continue
                    with socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(ETHERTYPE)) as port:
                        port.bind((args.interface, ETHERTYPE))
                        port.settimeout(0.2)
                        try:
                            relay(client, port, args.interface, args.desk)
                        except (ValueError, OSError) as error:
                            print(f"Desk disconnected: {error}", file=sys.stderr)
        finally:
            path.unlink(missing_ok=True)


if __name__ == "__main__":
    main()
