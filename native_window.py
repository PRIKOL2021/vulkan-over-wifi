"""Launch the matching native receiver for the single offline test window."""
import json
import os
from pathlib import Path
import subprocess as sp

from game_stream import pacing

ROOT = Path(__file__).resolve().parent
JPEG = ROOT / "receiver/target/release/v100-receiver.exe"
VIDEO = ROOT / "video/target/release/v100-video.exe"


def clean_env():
    return {k:v for k,v in os.environ.items() if not k.startswith(("VKREMOTE_", "V100_", "VK_"))}


def check_receiver(video=False):
    binary = VIDEO if video else JPEG
    result = sp.run([str(binary),"--version"], cwd=binary.parent, stdin=sp.DEVNULL,
                    capture_output=True, timeout=10, creationflags=sp.CREATE_NO_WINDOW,
                    env=clean_env())
    wanted = b"v100-video 0.1.0 V264 V265" if video else b"v100-receiver 0.1.0 OA01"
    if result.returncode or result.stdout.strip()!=wanted:
        raise RuntimeError(f"Unexpected receiver version for {binary.name}")


def parse_report(raw):
    if len(raw) > 128*1024:
        raise ValueError("Receiver report too large")
    obj = json.loads(raw)
    if type(obj) is not dict or obj.get("version") not in (1,2):
        raise ValueError("Unknown format")
    names = {"version","frames","missed","video_bytes","decode_ns","blit_ns"}
    if obj["version"]==2:
        names.add("tail_ns")
    if set(obj) != names | {"ready_us"} or any(type(obj[n]) is not int or
                                              not 0 <= obj[n] < 2**64 for n in names):
        raise ValueError("Invalid counters")
    times = obj["ready_us"]
    if (type(times) is not list or len(times)!=min(4096,obj["frames"]) or
            any(type(n) is not int or not 0<=n<2**64 for n in times) or
            any(b<=a for a,b in zip(times,times[1:])) or
            obj["video_bytes"] < 24*(obj["frames"]+obj["missed"])):
        raise ValueError("Invalid presentation times")
    return obj


class NativeStream:
    def __init__(self, channel, video=False):
        self.binary = VIDEO if video else JPEG
        self.channel = channel
        self.proc = self.game = None
        self.report = self.failure = None

    def attach(self, proc):
        if self.proc is not None:
            raise RuntimeError("Cannot reuse a display session")
        self.game = proc
        self.proc = sp.Popen([str(self.binary), "--pid", str(proc.pid)],cwd=self.binary.parent,
                stdin=self.channel.stdout,stdout=self.channel.stdin,stderr=sp.PIPE,
                creationflags=sp.CREATE_NO_WINDOW,env=clean_env())

    @property
    def error(self):
        if self.proc and self.proc.poll() is not None and self.game.poll() is None:
            return "Receiver stopped before the game"
        return self.failure

    def finish(self):
        if not self.proc or self.report is not None or self.failure:
            return
        try:
            _,raw = self.proc.communicate(timeout=5)
        except sp.TimeoutExpired:
            self.proc.terminate()
            self.proc.communicate()
            self.failure="Receiver did not exit"
            return
        if self.proc.returncode:
            self.failure="Receiver failed"
            return
        self.report=parse_report(raw)

    @property
    def frames(self):
        return self.report["frames"] if self.report else 0

    @property
    def missed(self):
        return self.report["missed"] if self.report else 0

    def cadence(self, frames):
        if not self.report or self.missed or self.frames<frames:
            raise ValueError("Incomplete display record")
        return pacing([t/1e6 for t in self.report["ready_us"]],frames)
