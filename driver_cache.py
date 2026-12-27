"""Forward the opt-in VCZ3 format without any decompression in the relay."""
import json
import struct

HEADER = struct.Struct("<I4sIIIQ")
MAX_RAW = 8 << 20
MAX_WIRE = 9 << 20
MODES = ("driver-off", "driver")


def verify(mode, rows, timeline):
    if mode not in MODES or len(rows) != len(timeline) or not rows:
        raise ValueError("Missing or unexpected driver trace")
    last = wire_sum = 0
    for row, event in zip(rows, timeline):
        if len(row) != 5 or any(type(n) is not int or n < 0 for n in row):
            raise ValueError("Invalid driver counters")
        seq, encode, raw, wire, restore = row
        if wire != event[4] or wire < 5 or restore > event[2]-event[0]+1:
            raise ValueError("Driver packet does not match transport")
        if seq:
            if (mode != "driver" or seq != last + 1 or encode > 0xffffffff
                    or not 4096 <= raw <= MAX_RAW or not 28 < wire <= MAX_WIRE+28 or event[5] != 1):
                raise ValueError("Invalid driver packet order or size")
            last = seq
        elif encode or raw or restore:
            raise ValueError("Plain command has driver counters")
        wire_sum += wire
    if mode == "driver" and not last:
        raise ValueError("No VCZ3 packets")
    return dict(mode=mode, verified=last, packets=len(rows), wire=wire_sum)


class DriverCache:
    def __init__(self, mode, timing):
        if mode not in MODES:
            raise ValueError("Unexpected driver mode")
        self.mode = mode
        self.driver_history = mode == "driver"
        self.seq = 0
        self.records = [] if timing else None

    def close(self):
        pass

    def transmit(self, packet, offers, send):
        seq = micros = raw = 0
        if packet[3] & 64:
            if not self.driver_history or len(packet) <= HEADER.size:
                raise ValueError("Driver history not negotiated or truncated")
            word, magic, seq, micros, raw, _ = HEADER.unpack_from(packet)
            if (word != 0xc0000000 | (len(packet)-4) or magic != b"VCZ3" or seq != self.seq + 1
                    or not 4096 <= raw <= MAX_RAW or len(packet) > MAX_WIRE+28):
                raise ValueError("Bad VCZ3 packet")
            self.seq = seq
        if self.records is not None:
            if len(self.records) >= 100000:
                raise ValueError("Excessive driver diagnostic records")
            self.records.append([seq, micros, raw, len(packet)])
        send(packet)
        return len(packet)

    def summary(self, log, timeline, home=None):
        rows, result = confirm(self.mode, self.records, log, timeline)
        if home is not None:
            (home/"driver-cache.json").write_text(json.dumps(rows), encoding="ascii")
        return result


def confirm(mode, records, log, timeline):
    receipts = [list(map(int, line.split()[1:])) for line in log.splitlines()
                if line.startswith(b"V100_DRIVER ")]
    rows = []
    i = 0
    for record in records:
        if record[0]:
            if i >= len(receipts) or len(receipts[i]) != 5 or record != receipts[i][:4]:
                raise ValueError("Missing or incorrect driver confirmation")
            rows.append(receipts[i])
            i += 1
        else:
            rows.append([*record, 0])
    if i != len(receipts):
        raise ValueError("Unexpected driver confirmations")
    return rows, verify(mode, rows, timeline)
