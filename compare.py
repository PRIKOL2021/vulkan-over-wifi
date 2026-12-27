"""Paired timedemo. Only fixed labels and numeric metrics reach the public table."""
from copy import copy
from math import isfinite
from statistics import mean
import sys


def check(row, config, gpu):
    os_name = "Linux" if config.server_game else "Windows"
    byte_field = "host_command_bytes" if config.server_game else "session_command_bytes"
    if not isinstance(row, dict) or not isinstance(row.get("gpu"), str) or not row["gpu"]:
        raise ValueError("Missing game result or GPU")
    if gpu is not None and row["gpu"] != gpu:
        raise ValueError("Device changed between runs")
    expected = dict(game_os=os_name, codec=config.codec, msaa=4 if config.msaa else 0,
                    history=config.history, render="3840x2160", stream="1280x720",
                    intervals=3397, missed=0)
    if any(type(row.get(k)) is not type(v) or row[k] != v for k,v in expected.items()):
        raise ValueError("Game profile changed or demo was incomplete")
    for k in ("engine_fps","output_fps","median_ms","p95_ms","max_ms"):
        if type(row.get(k)) not in (int,float) or not isfinite(row[k]) or row[k] <= 0:
            raise ValueError("Missing or invalid timing")
    if (type(row.get("frames")) is not int or not 3398 <= row["frames"] <= 3498
            or type(row.get(byte_field)) is not int or not 0 < row[byte_field] < 2**64
            or type(row.get("history_requests")) is not int or row["history_requests"] < 0
            or bool(row["history_requests"]) != config.history
            or not row["median_ms"] <= row["p95_ms"] <= row["max_ms"]
            or abs(row["engine_fps"]-row["output_fps"]) > max(1, row["engine_fps"]*.03)):
        raise ValueError("Frame counts, timings or requested history mode disagree")
    return (row["engine_fps"], row["output_fps"], row["p95_ms"], row[byte_field]/2**20)


def compare(args, run):
    first = bool(args.reverse)
    if args.codec not in ("jpeg","turbo","hevc"):
        raise ValueError("Unknown codec")
    engine = "Linux" if args.server_game else "Windows"
    profile = "MSAA 4x + RGBA16 + bloom" if args.msaa else "no MSAA"
    table = [
        f"OpenArena 0.8.8 · {engine} game · {args.codec} · {profile}",
        "3840 × 2160 render · 1280 × 720 stream · 3398 scored frames per run",
        "",
        "| Run | History | Engine FPS | Receiver fps | P95 ms | Command MiB |",
        "| --- | --- | ---: | ---: | ---: | ---: |",
    ]
    def add(label, mode, values):
        name = "on" if mode else "off"
        cols = " | ".join(f"{n:.2f}" for n in values)
        table.append(f"| {label} | {name} | {cols} |")

    samples = {False: [], True: []}
    gpu = None
    for i, mode in enumerate((first, not first, not first, first), 1):
        print(f"Timedemo {i}/4 · history {'on' if mode else 'off'}", file=sys.stderr, flush=True)
        config = copy(args)
        config.action = "arena"
        config.history = mode
        row = run(config)
        values = check(row, config, gpu)
        gpu = row["gpu"]
        add(i, mode, values)
        samples[mode].append(values)
    for mode in (False, True):
        add("Mean", mode, map(mean, zip(*samples[mode])))
    a,b = (mean(r[0] for r in samples[k]) for k in (False,True))
    table.extend(("", f"Mean engine change with history {100*(b/a-1):+.1f}%.",
                  "Command MiB covers the whole session including startup, before SSH framing.",
                  "Commands stay on Linux." if args.server_game else "Commands travel over the SSH tunnel."))
    return "\n".join(table)
