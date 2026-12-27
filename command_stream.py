"""One-shot replies sent by the dedicated Rust OpenArena session, via SSH.

The launcher only compares opaque, framed byte strings. It never interprets
Vulkan status or fabricates a reply. All video bypasses this connection.
"""
import contextlib
from time import perf_counter_ns

from game_stream import DisplayStream, LENGTH, message


def unbundle(raw):
    """VW01 + ordinary present + successful wait + 1..32 exact wait requests."""
    if len(raw) > 2048 or not raw.startswith(b"VW01"):
        raise ValueError("Invalid reply bundle")
    pos = 4
    parts = []
    while pos < len(raw):
        if len(parts) >= 34 or len(raw) - pos < 5:
            raise ValueError("Bad reply count or truncated header")
        size, = LENGTH.unpack_from(raw, pos)
        end = pos + 4 + size
        if not 0 < size <= 64 or end > len(raw):
            raise ValueError("Invalid nested message")
        parts.append(bytes(raw[pos:end]))
        pos = end
    if len(parts) < 3 or len(set(parts[2:])) != len(parts)-2:
        raise ValueError("Empty or duplicate reply key")
    return parts[0], parts[1], frozenset(parts[2:])


class CommandStream(DisplayStream):
    def __init__(self, port, token, paired):
        super().__init__(port, token)
        self.paired = paired
        self.offered = self.matches = self.expired = self.forwarded = 0
        self.timeline = None
        self.command_cache = None

    def enable_timing(self):
        """Only for a single measured replay, after setup and before launch."""
        if self.requests or self.timeline is not None:
            raise RuntimeError("Enable command timing before starting the game")
        self.timeline = []

    def _decoder(self):
        return contextlib.nullcontext()

    def stats(self):
        return dict(requests=self.requests, forwarded=self.forwarded, offers=self.offered,
                    matched=self.matches, expired=self.expired, sent_bytes=self.sent,
                    received_bytes=self.received)

    def _read_command(self, client):
        if getattr(self.command_cache, "driver_history", False):
            _, header, body = message(client, driver_history=True)
        else:
            _, header, body = message(client)
        return header + body

    def _relay(self, client, remote, decoder):
        # Both endpoints have finished the v3 handshake. Never reuse a
        # conditional response after a different command, disconnect or reset.
        pending = None
        timeline = self.timeline
        origin = perf_counter_ns() if timeline is not None else 0
        try:
            while not self.stop.is_set():
                packet = self._read_command(client)
                self.requests += 1
                if pending is not None:
                    reply, keys = pending
                    pending = None
                    if len(packet) <= 68 and bytes(packet) in keys:
                        self.matches += 1
                        client.sendall(reply)
                        continue
                    self.expired += 1
                if timeline is not None:
                    arrived = (perf_counter_ns()-origin)//1000
                if self.command_cache is None:
                    remote.sendall(packet)
                    size = len(packet)
                else:
                    size = self.command_cache.transmit(packet, self.offered, remote.sendall)
                if timeline is not None:
                    sent = (perf_counter_ns()-origin)//1000
                self.forwarded += 1
                self.sent += size
                try:
                    tagged, header, body = message(remote, display=self.paired, tagged_limit=2048)
                except (EOFError, ConnectionResetError) as err:
                    raise RuntimeError("Missing server response") from err
                if timeline is not None:
                    replied = (perf_counter_ns()-origin)//1000
                self.received += 4 + len(body)
                if tagged:
                    current, reply, keys = unbundle(body)
                    pending = reply, keys
                    self.offered += 1
                    client.sendall(current)
                else:
                    client.sendall(header + body)
                if timeline is not None:
                    # Scalar timing, byte count and flags only. No packet data.
                    delivered = (perf_counter_ns()-origin)//1000
                    if len(timeline) >= 100000:
                        raise RuntimeError("Diagnostic record limit reached")
                    timeline.append((arrived,sent,replied,delivered,size,
                                     packet[3] >> 7,int(tagged)))
        finally:
            if self.command_cache is not None:
                self.command_cache.close()
            if pending is not None:
                self.expired += 1
            # One authenticated client per OpenArena process.
            self.consumed = True
