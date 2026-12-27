"""Reproduce the published tables from the sanitized per-run CSV. No dependencies."""
import argparse
import csv
from decimal import Decimal, ROUND_HALF_UP, InvalidOperation
from pathlib import Path
from statistics import mean

ROOT = Path(__file__).resolve().parent
SERIES = ("linux", "replay", "encode")
GROUPS = (("dm6ish","ultra","turbo"), ("dm6ish","uhd","hevc"),
          ("standard","ultra","turbo"), ("standard","uhd","hevc"),
          ("standard","ultra","hevc"), ("standard","uhd","turbo"))
KEYS = "source demo render codec mode".split()
METRICS = (
    "frames missed intervals game_fps output_fps median_ms p95_ms max_ms over_50 over_100 "
    "command_kib verified pack_ms restore_ms prepare_ms reply_ms service_ms rpcs encode_ms "
    "tx rx gpu sm vram temp blit_ms cpu_encode_ms extra_relay_ms wait_raw_ms verify_ms computed"
).split()
ENCODE = set(METRICS[-5:])
BEGIN = "<!-- measured-rows -->"
END = "<!-- end-measured-rows -->"


def order(series, index):
    if series == "encode":
        initial = ("SRH","RHS","HSR","HRS","SHR","RSH")[index]
    else:
        initial = "SH" if index % 2 == 0 else "HS"
    names = {"S":"stock","H":"history","R":"relay"}
    return [names[k] for k in initial + initial[::-1]]


def checked(row, identity):
    if tuple(row[k] for k in KEYS) != identity:
        raise ValueError(f"Unexpected run. Expected {identity}")
    source, demo, _, _, mode = identity
    absent = set()
    if source != "linux":
        absent.add("game_fps")
    if source != "linux" or mode != "history":
        absent.add("pack_ms")
    if mode == "stock":
        absent.add("restore_ms")
    if source != "encode":
        absent.update(ENCODE)
    values = {}
    for key in METRICS:
        if key in absent:
            if row[key] != "":
                raise ValueError(f"Unavailable metric {key} must stay blank")
        else:
            try:
                n = Decimal(row[key])
            except (TypeError, InvalidOperation) as exc:
                raise ValueError(f"Invalid metric {key}") from exc
            if not n.is_finite() or n < 0:
                raise ValueError(f"Invalid metric {key}")
            if key in {"frames","missed","intervals","verified","over_50","over_100","computed"} and n%1:
                raise ValueError(f"Non-integral count for {key}")
            values[key] = n
    frames = 1661 if demo == "dm6ish" else 3398
    if (values["frames"] != frames or values["missed"] != 0 or values["intervals"] != frames-1
            or not 0 < values["median_ms"] <= values["p95_ms"] <= values["max_ms"]
            or not 0 <= values["over_100"] <= values["over_50"] < frames
            or not 0 <= values["gpu"] <= 100 or not values["output_fps"]
            or not values["command_kib"] or not values["blit_ms"]
            or bool(values["verified"]) != (mode != "stock")
            or (mode != "stock" and values["verified"] < Decimal(".95")*(frames-1))
            or (source == "encode" and values["computed"] < Decimal(".95")*(frames-1))):
        raise ValueError(f"Timing or counter mismatch for {identity}")
    if source == "linux" and (values["game_fps"] <= 0 or
            abs(values["game_fps"]-values["output_fps"]) > max(1, Decimal(".03")*values["game_fps"])):
        raise ValueError("Engine and viewer rates disagree")
    return values


def read(rows, series=SERIES):
    data = {}
    stream = iter(rows)
    for name in series:
        groups = []
        for i, group in enumerate(GROUPS):
            samples = {}
            for mode in order(name, i):
                row = next(stream, None)
                if row is None or list(row) != KEYS + METRICS:
                    raise ValueError("Missing or unexpected row/column")
                checked_data = checked(row,(name,*group,mode))
                samples.setdefault(mode,[]).append(checked_data)
            groups.append(samples)
        data[name] = groups
    if next(stream, None) is not None:
        raise ValueError("Additional rows in CSV")
    return data


def rounded(value, digits=2):
    return value.quantize(Decimal(1).scaleb(-digits), rounding=ROUND_HALF_UP)


def summaries(groups, series):
    metric = "game_fps" if series == "linux" else "output_fps"
    for i in (2,4,5,3,0,1):
        demo, render, codec = GROUPS[i]
        samples = groups[i]
        def avg(mode, col=metric):
            return mean(r[col] for r in samples[mode])
        stock = avg("stock")
        direct = avg("history")
        def change(base):
            return f"{rounded(100*(direct/avg(base)-1),1):+.1f}%"
        def pair(col, base="stock", digits=2):
            return f"{rounded(avg(base,col),digits)} → {rounded(avg('history',col),digits)}"
        cols = [demo, "4×" if render == "ultra" else "off", "HEVC" if codec == "hevc" else "TurboJPEG"]
        if series == "encode":
            cols.extend((str(rounded(stock)), str(rounded(avg("relay"))), str(rounded(direct)),
                         change("relay"), change("stock"), pair("p95_ms","relay")))
        else:
            cols.extend((pair(metric), change("stock"), pair("command_kib", digits=1),
                         pair("p95_ms")))
        yield "| " + " | ".join(cols) + " |"


def markdown(data):
    labels = {"linux":"Live Linux game · engine FPS",
              "replay":"Prepared Windows commands · receiver frames/s",
              "encode":"Windows laptop compression · receiver frames/s"}
    lines = []
    for series,groups in data.items():
        total = int(sum(r["frames"] for samples in groups for rows in samples.values() for r in rows))
        lines.extend((f"### {labels[series]}", "", f"{total:,} scored frames, zero missed.", ""))
        header = "| Demo | MSAA | Video | "
        if series == "encode":
            lines.extend((header+"Stock | Relay | History | vs relay | vs stock | P95 ms, relay → history |",
                          "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |"))
        else:
            lines.extend((header+"Stock → history | Change | Command KiB/interval | P95 ms |",
                          "| --- | --- | --- | ---: | ---: | ---: | ---: |"))
        lines.extend(summaries(groups,series))
        lines.append("")
    return "\n".join(lines).strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare CSV with BENCHMARKS.md")
    args = parser.parse_args()
    with (ROOT/"runs.csv").open(newline="", encoding="utf-8") as file:
        report = markdown(read(csv.DictReader(file)))
    if args.check:
        doc = (ROOT/"BENCHMARKS.md").read_text(encoding="utf-8")
        if (doc.count(BEGIN) != 1 or doc.count(END) != 1 or
                doc.split(BEGIN)[1].split(END)[0].strip() != report):
            raise SystemExit("Published table differs from runs.csv")
        print("OK. All 84 runs match the published tables.")
    else:
        print(report)


if __name__ == "__main__":
    main()
