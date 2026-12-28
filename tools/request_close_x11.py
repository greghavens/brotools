"""Send WM_DELETE_WINDOW to the isolated desktop test under Xvfb without a window manager."""
import ctypes as c
import sys

class ClientMessage(c.Structure):
    _fields_ = [
        ("kind", c.c_int), ("serial", c.c_ulong), ("send_event", c.c_int),
        ("display", c.c_void_p), ("window", c.c_ulong), ("message_type", c.c_ulong),
        ("format", c.c_int), ("data", c.c_long * 5),
    ]

class Event(c.Union):
    _fields_ = [("message", ClientMessage), ("padding", c.c_long * 24)]

def close_request(window):
    x = c.CDLL("libX11.so.6")
    x.XOpenDisplay.argtypes = [c.c_char_p]
    x.XOpenDisplay.restype = c.c_void_p
    x.XInternAtom.argtypes = [c.c_void_p, c.c_char_p, c.c_int]
    x.XInternAtom.restype = c.c_ulong
    x.XSendEvent.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_long, c.POINTER(Event)]
    x.XCloseDisplay.argtypes = [c.c_void_p]
    display = x.XOpenDisplay(None)
    if not display:
        raise RuntimeError("X11 display unavailable")
    try:
        event = Event()
        event.message.kind = 33  # ClientMessage
        event.message.display = display
        event.message.window = window
        event.message.message_type = x.XInternAtom(display, b"WM_PROTOCOLS", 0)
        event.message.format = 32
        event.message.data[0] = x.XInternAtom(display, b"WM_DELETE_WINDOW", 0)
        if not x.XSendEvent(display, window, 0, 0, c.byref(event)):
            raise RuntimeError("X11 close request failed")
    finally:
        x.XCloseDisplay(display)

if __name__ == "__main__":
    close_request(int(sys.argv[1]))
