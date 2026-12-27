"""Local display decoder for one OpenArena SSH session. No third-party DLLs.

The original ICD connects to a private loopback port. Its requests and lossless
responses are passed on unchanged. A tagged reply contains a JPEG and a normal
Vulkan response prefix. The Windows imaging library expands the display pixels.
"""
import contextlib
import ctypes as c
import hmac
import socket
import statistics
import struct
import threading
import time
from collections import deque

MAGIC = b"VKREMOTE"
TAG = 1 << 30
MAX_MESSAGE = 256 << 20
MAX_PICTURE = 32 << 20
LENGTH = struct.Struct("<I")
LAYOUT = struct.Struct("<III")


class Startup(c.Structure):
    _fields_ = [("version", c.c_uint), ("debug", c.c_void_p),
                ("no_thread", c.c_int), ("no_codecs", c.c_int)]


class Bitmap(c.Structure):
    _fields_ = [("width", c.c_uint), ("height", c.c_uint), ("stride", c.c_int),
                ("format", c.c_int), ("data", c.c_void_p), ("reserved", c.c_size_t)]


class Decoder:
    """GDI+ reads a JPEG from memory into a top-down BGRA bitmap."""
    def __init__(self):
        self.api = c.WinDLL("gdiplus.dll", winmode=0x800)
        self.mem = c.WinDLL("shlwapi.dll", winmode=0x800).SHCreateMemStream
        self.mem.argtypes, self.mem.restype = [c.c_char_p, c.c_uint], c.c_void_p
        pointer = c.c_void_p
        self.api.GdiplusStartup.argtypes = [c.POINTER(c.c_size_t), c.POINTER(Startup), pointer]
        self.api.GdiplusShutdown.argtypes = [c.c_size_t]
        self.api.GdiplusShutdown.restype = None
        self.api.GdipLoadImageFromStream.argtypes = [pointer, c.POINTER(pointer)]
        self.api.GdipDisposeImage.argtypes = [pointer]
        self.api.GdipGetImageWidth.argtypes = [pointer, c.POINTER(c.c_uint)]
        self.api.GdipGetImageHeight.argtypes = [pointer, c.POINTER(c.c_uint)]
        self.api.GdipBitmapLockBits.argtypes = [pointer, pointer, c.c_uint, c.c_int, c.POINTER(Bitmap)]
        self.api.GdipBitmapUnlockBits.argtypes = [pointer, c.POINTER(Bitmap)]
        self.id = c.c_size_t()
        # Restrict GDI+ to the image codecs shipped with Windows.
        config = Startup(1, None, 0, 1)
        if self.api.GdiplusStartup(c.byref(self.id), c.byref(config), None):
            raise RuntimeError("Could not start GDI+.")

    def close(self):
        if self.id.value:
            self.api.GdiplusShutdown(self.id)
            self.id.value = 0

    def decode(self, jpeg, w, h):
        if not (0 < w <= 4096 and 0 < h <= 4096 and 4 <= len(jpeg) <= MAX_PICTURE
                and jpeg.startswith(b"\xff\xd8") and jpeg.endswith(b"\xff\xd9")):
            raise ValueError("Invalid JPEG packet")
        stream = self.mem(jpeg, len(jpeg))
        if not stream:
            raise MemoryError("JPEG stream")
        image = c.c_void_p()
        a = self.api
        try:
            if a.GdipLoadImageFromStream(stream, c.byref(image)) or not image:
                raise ValueError("GDI+ could not read JPEG")
            iw, ih = c.c_uint(), c.c_uint()
            if (a.GdipGetImageWidth(image, c.byref(iw)) or a.GdipGetImageHeight(image, c.byref(ih))
                    or (iw.value, ih.value) != (w, h)):
                raise ValueError("Frame dimensions mismatch")
            rect = (c.c_int * 4)(0, 0, w, h)
            bits = Bitmap()
            if a.GdipBitmapLockBits(image, rect, 1, 0x26200A, c.byref(bits)):
                raise ValueError("Cannot lock BGRA bitmap")
            try:
                if not bits.data or (bits.width, bits.height, bits.stride) != (w, h, 4*w):
                    raise ValueError("Unexpected bitmap layout")
                return c.string_at(bits.data, 4*w*h)
            finally:
                a.GdipBitmapUnlockBits(image, c.byref(bits))
        finally:
            if image:
                a.GdipDisposeImage(image)
            # Release the memory IStream after disposing its image.
            methods = c.cast(stream, c.POINTER(c.POINTER(c.c_void_p))).contents
            c.WINFUNCTYPE(c.c_ulong, c.c_void_p)(methods[2])(stream)


def exact(sock, count):
    first = sock.recv(count)
    if len(first) == count:
        return first
    if not first:
        raise EOFError
    buf = bytearray(count)
    buf[:len(first)] = first
    offset = len(first)
    view = memoryview(buf)
    while offset < count:
        n = sock.recv_into(view[offset:])
        if not n:
            raise EOFError
        offset += n
    return buf


def message(sock, *, display=False, limit=MAX_MESSAGE, tagged_limit=MAX_PICTURE, driver_history=False):
    header = exact(sock, 4)
    size, = LENGTH.unpack(header)
    picture = bool(size & TAG)
    if picture and driver_history and not display:
        count = size & (TAG - 1)
        if not size & (1 << 31) or not 24 < count <= min((9 << 20) + 24, limit):
            raise ValueError("Invalid driver history header")
        return False, header, exact(sock, count)
    if picture and (not display or size & (1 << 31)):
        raise ValueError("Unexpected packet type")
    size &= TAG - 1
    if not (0 < size <= min(tagged_limit if picture else MAX_MESSAGE, limit)):
        raise ValueError("Invalid packet size")
    return picture, header, exact(sock, size)


def unpack(body, decoder):
    if len(body) < LAYOUT.size:
        raise ValueError("Truncated display packet")
    w, h, n = LAYOUT.unpack_from(body)
    if not (0 < w <= 4096 and 0 < h <= 4096 and 1 <= n <= 128 and LAYOUT.size+n < len(body)):
        raise ValueError("Invalid display header")
    prefix = body[LAYOUT.size:LAYOUT.size+n]
    decoded = decoder.decode(bytes(body[LAYOUT.size+n:]), w, h)
    if len(decoded) != 4*w*h:
        raise ValueError("Invalid display output")
    return LENGTH.pack(n+len(decoded)) + prefix, decoded


def pacing(ready, frames):
    if not frames or not 3 <= frames <= len(ready):
        return {}
    # Last N decoded frames, dropping map loading. This is a pacing metric,
    # not a measure of input-to-photon latency.
    times = list(ready)[-frames:]
    gaps = [(b-a)*1000 for a, b in zip(times, times[1:])]
    return dict(intervals=len(gaps), median_ms=round(statistics.median(gaps), 2),
                p95_ms=round(statistics.quantiles(gaps, n=100, method="inclusive")[94], 2),
                max_ms=round(max(gaps), 2), output_fps=round(len(gaps)/(times[-1]-times[0]), 2))


class DisplayStream:
    """One loopback-only forwarder. The SSH session still authenticates every client."""
    def __init__(self, port, token):
        self.upstream = ("127.0.0.1", port)
        self.expected = b"\x03\x40" + token.encode("ascii")  # v3, 64 byte token
        self.stop = threading.Event()
        self.worker = threading.Thread(target=self._serve, name="OpenArena display", daemon=True)
        self.peers = ()
        self.frames = self.sent = self.received = self.requests = 0
        self.decode_seconds = 0.0
        self.ready = deque(maxlen=4096)
        self.error = None
        self.consumed = False

    def __enter__(self):
        self.listener = socket.socket()
        try:
            if hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
                self.listener.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
            self.listener.bind(("127.0.0.1", 0))
            self.listener.listen(2)
            self.listener.settimeout(.3)
            self.port = self.listener.getsockname()[1]
            self.worker.start()
        except BaseException:
            self.listener.close()
            raise
        return self

    def __exit__(self, *_):
        self.stop.set()
        self.listener.close()
        for sock in self.peers:
            with contextlib.suppress(OSError):
                sock.shutdown(socket.SHUT_RDWR)
        self.worker.join(5)
        self.expected = b""

    def stats(self, frames=None):
        result = dict(frames=self.frames, requests=self.requests, sent_bytes=self.sent,
                      received_bytes=self.received, decode_seconds=round(self.decode_seconds, 4))
        result.update(pacing(self.ready, frames))
        return result

    def _decoder(self):
        return contextlib.closing(Decoder())

    def _serve(self):
        try:
            with self._decoder() as decoder:
                while not self.stop.is_set():
                    try:
                        client, _ = self.listener.accept()
                    except socket.timeout:
                        continue
                    with client:
                        try:
                            self._forward(client, decoder)
                        except (EOFError, ConnectionResetError, BrokenPipeError):
                            pass
                        finally:
                            self.peers = ()
                    if self.consumed:
                        self.listener.close()
                        return
        except Exception as error:
            if not self.stop.is_set():
                # Never include byte strings from the connection in an error.
                self.error = type(error).__name__
                self.listener.close()

    def _forward(self, client, decoder):
        self.peers = (client,)
        client.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        client.settimeout(4)
        try:
            if exact(client, 8) != MAGIC:
                return
            client.sendall(MAGIC)
            _, header, hello = message(client, limit=128)
            if not hmac.compare_digest(hello, self.expected):
                return
        except (ValueError, socket.timeout):
            return
        with socket.create_connection(self.upstream, timeout=5) as remote:
            self.peers = (client, remote)
            remote.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            remote.sendall(MAGIC)
            if exact(remote, 8) != MAGIC:
                raise ValueError("Invalid server hello")
            remote.sendall(header + hello)
            _, header, data = message(remote, limit=1024)
            client.sendall(header + data)
            client.settimeout(None)
            remote.settimeout(90)
            self._relay(client, remote, decoder)

    def _relay(self, client, remote, decoder):
        while not self.stop.is_set():
            _, header, data = message(client)
            remote.sendall(header + data)
            self.sent += len(data) + 4
            self.requests += 1
            picture, header, data = message(remote, display=True)
            self.received += len(data) + 4
            if picture:
                start = time.perf_counter()
                prefix, pixels = unpack(data, decoder)
                self.decode_seconds += time.perf_counter() - start
                client.sendall(prefix)
                client.sendall(pixels)
                self.ready.append(time.perf_counter())
                self.frames += 1
            else:
                client.sendall(header + data)
