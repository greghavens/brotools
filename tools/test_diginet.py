"""Standalone offline desk checks. No network interface or permissions needed."""
import socket
import struct
import threading
import unittest

import diginet as link


MAC = link.address("00:a0:7e:01:02:03")
SOURCE = ("desk", link.ETHERTYPE, 1, 1, MAC)


def frame(kind, body=b"", count=0):
    return struct.pack(">HHIIHBB", 16 + len(body), sum(body), 1, 0, 0, kind, count) + body


class Desk(unittest.TestCase):
    def test_boundaries(self):
        data = frame(link.CONTROL, b"abc", 1)
        self.assertEqual(link.receive(data + bytes(30), SOURCE, "desk", MAC), data)
        self.assertIsNone(link.receive(data, SOURCE, "other", MAC))
        self.assertIsNone(link.receive(data, SOURCE, "desk", MAC[::-1]))
        self.assertIsNone(link.receive(data[:-1] + b"!", SOURCE, "desk", MAC))
        self.assertIsNone(link.receive(data[:-1], SOURCE, "desk", MAC))
        self.assertRaises(link.argparse.ArgumentTypeError, link.address, "00:00:00:01:02:03")
        pending = bytearray(data + data[:2])
        self.assertEqual(list(link.split(pending)), [data])
        pending.extend(data[2:])
        self.assertEqual(list(link.split(pending)), [data])
        for bad in (frame(2), frame(link.ACK, b"x"), frame(link.CONTROL, b"x", 49), bytes(2)):
            with self.assertRaises(ValueError):
                list(link.split(bytearray(bad)))

    def test_handshake_and_disconnect(self):
        class Simulated:
            def fileno(self):
                return device.fileno()

            def recvfrom(self, size):
                return device.recv(size), SOURCE

            def sendto(self, data, target):
                if target != ("desk", link.ETHERTYPE, 0, 0, MAC):
                    raise AssertionError("wrong desk")
                return device.send(data)

        app, helper = socket.socketpair()
        desk, device = socket.socketpair(type=socket.SOCK_DGRAM)
        errors = []

        def run():
            try:
                link.relay(helper, Simulated(), "desk", MAC)
            except Exception as exc:
                errors.append(exc)

        with app, helper, desk, device:
            desk.settimeout(2)
            app.settimeout(2)
            thread = threading.Thread(target=run, daemon=True)
            thread.start()
            hello = frame(link.OFFLINE, bytes(24) + b"MAINUNIT\0")
            desk.send(hello)
            self.assertEqual(app.recv(1024), hello)
            wake = frame(link.WAKE)
            app.sendall(wake[:1])
            app.sendall(wake[1:])
            self.assertEqual(desk.recv(1024), wake)
            app.shutdown(socket.SHUT_WR)
            thread.join(2)
            self.assertFalse(thread.is_alive())
            self.assertEqual(errors, [])


if __name__ == "__main__":
    unittest.main()
