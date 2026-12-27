"""The optional Linux-game path. Commands stay on the host. Video goes to Windows."""
import contextlib
import json
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile
import time

from command_stream import CommandStream
from driver_cache import DriverCache
from native_window import NativeStream, check_receiver
import wifi


def host():
    """Called under xvfb-run by the Windows controller. No network listener here."""
    if not sys.platform.startswith("linux") or sys.argv[1:] != ["--host"]:
        raise ValueError("This worker needs Linux and one session on standard input")
    cfg = json.loads(sys.stdin.buffer.readline(2048))
    token = cfg["token"]
    if (not re.fullmatch(r"[a-f0-9]{64}",token) or not wifi.valid_port(cfg["port"]) or
            not all(type(cfg[k]) is bool for k in ("msaa","history"))):
        raise ValueError("Invalid host configuration")
    games = (Path.home()/wifi.home_path(cfg["folder"])).resolve(strict=True)
    lib = (wifi.ROOT/"target/release/libvkremote_icd.so").resolve(strict=True)
    exe = (games/"quake3e-vulkan.x64").resolve(strict=True)
    if not games.is_relative_to(Path.home()) or not exe.is_relative_to(games):
        raise ValueError("The test expects a game installed inside the user's home")
    if not (games/"baseoa/demos"/wifi.DEMO).is_file():
        raise ValueError("Missing OpenArena demo")
    history = cfg["history"]
    with tempfile.TemporaryDirectory(prefix="vulkan-wifi-demo-") as tmp:
        home = Path(tmp)
        args = wifi.arena_args(games,home,cfg["msaa"])
        args[0] = str(exe)
        cache = DriverCache("driver" if history else "driver-off", False)
        with CommandStream(cfg["port"],token,True) as relay:
            relay.command_cache = cache
            env = wifi.client_env(home,lib,relay.port,token)
            env.update(VKREMOTE_BATCH_LIMIT="4096", VKREMOTE_ASYNC_SUBMIT="1",
                       VKREMOTE_PIGGYBACK_SYNC="1", VKREMOTE_COMMAND_HISTORY=str(int(history)),
                       VK_LOADER_LAYERS_DISABLE="~implicit~", V100_COUNT_FRAMES="1")
            proc = sp.run(args, cwd=games, env=env, stdin=sp.DEVNULL, stdout=sp.DEVNULL,
                          stderr=sp.PIPE, timeout=540)
            relay.worker.join(timeout=3)
            if proc.returncode or relay.error or relay.worker.is_alive():
                raise RuntimeError("The engine or the host command channel failed")
            presents = proc.stderr.count(b"vkQueuePresentKHR:")
        log = (home/"baseoa/qconsole.log").read_text(encoding="utf-8",errors="replace")
        score = re.findall(r"^3398 frames, [0-9.]+ seconds: ([0-9.]+) fps",log,re.M)
        if (len(score)!=1 or not 3398 <= presents <= 3498 or "3840 x 2160" not in log
                or f'{cfg["gpu"]} (Remote)' not in log or ("...using 4x MSAA" in log)!=cfg["msaa"]
                or (history and not cache.seq)):
            raise ValueError("Unexpected game result, Vulkan device, resolution or history state")
        print(json.dumps(dict(engine_fps=float(score[0]),frames=presents,
                              host_command_bytes=relay.sent,history_requests=cache.seq)))


def execute(a,token,port,gpu,display,viewer):
    launch = (f'cd "$HOME/{wifi.home_path(a.project)}" && '
              "exec xvfb-run -a -s '-screen 0 1280x720x24 -nolisten tcp' python3 -EBs arena_host.py --host")
    cmd = [*wifi.ssh_base(),"-o","ClearAllForwardings=yes",a.ssh,launch]
    cfg = dict(folder=a.server_game, port=port, token=token, history=a.history, msaa=a.msaa, gpu=gpu)
    data = (json.dumps(cfg)+"\n").encode()
    with sp.Popen(cmd, stdin=sp.PIPE, stdout=sp.PIPE, env=wifi.clean()) as worker:
        try:
            end = time.monotonic()+570
            while True:
                try:
                    output,_ = worker.communicate(data,timeout=.5)
                    break
                except sp.TimeoutExpired:
                    data=None
                if display.error or viewer.poll() is not None or time.monotonic()>end:
                    raise RuntimeError("Viewer closed, timed out, or unable to draw the complete surface")
            if worker.returncode or len(output)>2048:
                raise RuntimeError("Linux game worker failed")
            return json.loads(output)
        finally:
            if worker.poll() is None:
                worker.terminate()


def run_remote(a):
    video = a.codec=="hevc"
    check_receiver(video)
    with wifi.session(a) as (token,channel,gpu,port):
        display = NativeStream(channel,video)
        style = sp.STARTUPINFO()
        style.dwFlags |= sp.STARTF_USESHOWWINDOW
        style.wShowWindow = 4
        title = f"Linux timedemo  /  {gpu}  /  {a.codec}  /  history {a.history}"
        with sp.Popen([sys.executable,"-IB",str(wifi.ROOT/"viewer.py"),title],
                      startupinfo=style,stdin=sp.PIPE,stdout=sp.PIPE,env=wifi.clean(),
                      creationflags=sp.CREATE_NO_WINDOW) as viewer:
            try:
                if viewer.stdout.readline().strip()!=b"READY":
                    raise RuntimeError("Could not open the Windows demo viewer")
                display.attach(viewer)
                result = execute(a,token,port,gpu,display,viewer)
            finally:
                with contextlib.suppress(BrokenPipeError):
                    viewer.stdin.close()
                try:
                    viewer.wait(timeout=5)
                except sp.TimeoutExpired:
                    viewer.terminate()
                    viewer.wait(timeout=5)
                display.finish()
            summary = viewer.stdout.read().strip().split()
            if (len(summary)!=2 or summary[0]!=b"DONE" or int(summary[1])<10 or display.error
                    or display.frames!=result["frames"] or display.missed):
                raise ValueError("Incomplete display record")
        return dict(gpu=gpu, game_os="Linux", render="3840x2160", stream="1280x720",
            codec=a.codec, history=a.history, msaa=4 if a.msaa else 0, missed=display.missed,
            **result, **display.cadence(3398))


if __name__=="__main__":
    host()
