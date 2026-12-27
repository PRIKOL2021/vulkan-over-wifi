"""Run one trusted Vulkan test against a private, one-shot Linux session."""
import argparse
from contextlib import contextmanager, suppress
import json
import os
from pathlib import Path
import queue
import re
import secrets
import shutil
import socket
import subprocess as sp
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parent
WIN = os.name == "nt"
LOOP = "127.0.0.1"
ICD = "vkremote_icd.dll" if WIN else "libvkremote_icd.so"
DEMO = "demo088-test1.dm_71"
ALIAS = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,62}")


def home_path(name):
    """Only plain components below the remote home, even in shell commands."""
    if not name or len(name)>200 or not all(ALIAS.fullmatch(s) for s in name.split("/")):
        raise ValueError("Expected a simple relative directory below the remote home")
    return name


def cli(args):
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("action", choices=("probe", "arena", "compare"))
    destination = p.add_mutually_exclusive_group(required=True)
    destination.add_argument("--ssh", help="trusted alias in your OpenSSH config")
    destination.add_argument("--local", action="store_true", help="Linux loopback probe")
    p.add_argument("--gpu", type=int, default=0, choices=range(16))
    p.add_argument("--project", type=home_path, default="vulkan-over-wifi", help="remote checkout below HOME")
    p.add_argument("--icd", type=Path, default=ROOT/"target/release"/ICD)
    location = p.add_mutually_exclusive_group()
    location.add_argument("--game-dir", type=Path, help="Windows directory with quake3e-vulkan.x64.exe and baseoa/")
    location.add_argument("--server-game", type=home_path, help="Linux game directory below the SSH user's home")
    p.add_argument("--history", action="store_true", help="VCZ3 in the experimental ICD")
    p.add_argument("--reverse", action="store_true", help="compare history on/off/off/on")
    p.add_argument("--msaa", action="store_true", help="MSAA 4x, 16-bit render buffer and bloom")
    p.add_argument("--codec", choices=("jpeg", "turbo", "hevc"), default="jpeg")
    a = p.parse_args(args)
    if a.ssh and not ALIAS.fullmatch(a.ssh):
        p.error("--ssh requires a host alias, not a command, address with port, or username")
    if a.ssh is not None and not a.ssh:
        p.error("Empty host alias")
    if a.action == "probe" and (a.history or a.msaa or a.game_dir or a.server_game or a.codec != "jpeg"):
        p.error("The probe uses ordinary requests and has no display stream")
    if a.local and (not sys.platform.startswith("linux") or a.action != "probe"):
        p.error("--local is a Linux-only probe")
    if a.reverse and a.action != "compare":
        p.error("--reverse only applies to compare")
    if a.action == "compare" and a.history:
        p.error("compare automatically controls --history")
    if a.action != "probe" and (not WIN or not (a.game_dir or a.server_game)):
        p.error("arena needs Windows x64, --ssh and either --game-dir or --server-game")
    return a


def clean():
    return {k:v for k,v in os.environ.items()
            if not k.startswith(("VKREMOTE_", "V100_", "VK_", "VULKAN_WIFI_"))}


def settings(a):
    config = {"VULKAN_WIFI_INDEX": str(a.gpu)}
    if a.action in ("arena","compare"):
        config.update(V100_WIFI_PIPELINE="76", V100_WIFI_BANDS="1", V100_WIFI_TIMING="0",
                      V100_OA_MSAA="4" if a.msaa else "0", V100_OA_FLIGHT="2",
                      V100_OA_CONFIRM="1", V100_OA_CACHE="driver" if a.history else "0")
        if a.codec != "jpeg":
            config.update(V100_OA_CODEC=a.codec, V100_OA_PRESET="1", V100_OA_MBPS="24",
                          V100_OA_COMPACT="1")
    return config


def ssh_base():
    ssh = str(Path(os.environ["SystemRoot"])/"System32/OpenSSH/ssh.exe") if WIN else "ssh"
    return [ssh, "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes", "-o",
            "UpdateHostKeys=no", "-o", "ForwardAgent=no", "-o", "ForwardX11=no", "-o",
            "Compression=no", "-o", "ControlPath=none", "-o", "ConnectTimeout=12", "-o",
            "ExitOnForwardFailure=yes", "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3"]


def ssh_args(alias, local, remote, config, project="vulkan-over-wifi", forward=True):
    # All fields interpolated into the remote shell are closed-set constants.
    if (not ALIAS.fullmatch(alias) or not valid_port(local) or not valid_port(remote)
            or not all(re.fullmatch(r"[A-Z0-9_]+", k) and re.fullmatch(r"[a-z0-9]+",v)
                       for k,v in config.items())):
        raise ValueError("Invalid host, port or session parameters")
    env = " ".join(f"{key}={value}" for key,value in config.items())
    server = f'exec env {env} "$HOME/{home_path(project)}/target/release/v100-session" {remote}'
    ports = ["-L", f"{LOOP}:{local}:{LOOP}:{remote}"] if forward else ["-o","ClearAllForwardings=yes"]
    return [*ssh_base(),*ports,alias,server]


def valid_port(value):
    return type(value) is int and 1024 <= value <= 65535


def ready(channel, port):
    result = queue.Queue()
    def read():
        result.put(channel.stdout.readline(1024))
    worker = threading.Thread(target=read, daemon=True)
    worker.start()
    try:
        try:
            greeting = result.get(timeout=30).decode("utf-8", "replace").strip()
        except queue.Empty:
            channel.kill()
            raise RuntimeError("No server reply within 30 seconds") from None
    finally:
        worker.join(timeout=3)
    prefix = f"V100_READY {port} "
    name = greeting.removeprefix(prefix)
    if not greeting.startswith(prefix) or not name or not name.isprintable():
        raise RuntimeError("Expected the Linux session greeting. Check the SSH alias and server build.")
    return name


@contextmanager
def session(a):
    if not a.server_game:
        lib = a.icd.resolve(strict=True)
        if not lib.is_file() or lib.suffix.lower() != (".dll" if WIN else ".so"):
            raise ValueError("Expected a locally built Vulkan library for this platform")
    with socket.socket() as sock:
        sock.bind((LOOP,0))
        port = sock.getsockname()[1]
    remote = port if a.local else 40000 + secrets.randbelow(18000)
    env = clean()
    params = settings(a)
    if a.local:
        cmd = [str(ROOT/"target/release/v100-session"),str(remote)]
        env.update(params)
    else:
        cmd = ssh_args(a.ssh, port, remote, params, a.project, not a.server_game)
    with tempfile.TemporaryDirectory(prefix="vulkan-wifi-") as tmp:
        channel = sp.Popen(cmd, stdin=sp.PIPE, stdout=sp.PIPE, bufsize=0, env=env)
        try:
            token = secrets.token_hex(32)
            channel.stdin.write((token+"\n").encode("ascii"))
            channel.stdin.flush()
            gpu = ready(channel, remote)
            if a.server_game:
                yield token, channel, gpu, remote
            else:
                app = client_env(Path(tmp),lib,port,token)
                yield app, channel, gpu, port
        finally:
            with suppress(BrokenPipeError):
                channel.stdin.close()
            try:
                channel.wait(timeout=5)
            except sp.TimeoutExpired:
                channel.kill()
                channel.wait()
            channel.stdout.close()


def client_env(tmp,lib,port,token):
    manifest = tmp/"icd.json"
    manifest.write_text(json.dumps({"file_format_version":"1.0.0",
        "ICD":{"api_version":"1.1.0","library_path":str(lib)}}), encoding="utf-8")
    app = clean()
    app.update(VK_DRIVER_FILES=str(manifest), VK_ICD_FILENAMES=str(manifest),
               VKREMOTE_SERVER=f"{LOOP}:{port}", VKREMOTE_TOKEN=token,
               VKREMOTE_FRAME_DELTA="0", VK_LOADER_DEBUG="error")
    return app


def check_probe(result, gpu):
    expected = (gpu+" (Remote)").encode()
    if result.returncode == 0 and expected in result.stdout:
        return
    for code, text in ((577,"Signature verification failed"), (4551,"App control blocked the library")):
        # Report only the error category. The loader can include local paths.
        if re.search(rb"(?<![0-9])"+str(code).encode()+rb"(?![0-9])",result.stderr):
            raise RuntimeError(f"{text} ({code}). Keep security policy enabled. See COMPATIBILITY.md.")
    raise RuntimeError("The Vulkan probe did not enumerate the requested remote device")


def probe(a):
    exe = shutil.which("vulkaninfo")
    if not exe:
        raise RuntimeError("Install Vulkan Tools on the client to run the probe")
    with session(a) as (app, channel, gpu, _):
        result = sp.run([exe, "--summary"], env=app, stdin=sp.DEVNULL,
                        stdout=sp.PIPE, stderr=sp.PIPE, timeout=60)
        check_probe(result, gpu)
        print(f"Vulkan  |  {gpu} (Remote)")


def arena_args(folder, home, msaa):
    switches = dict(fs_basegame="baseoa", fs_basepath=str(folder), fs_homepath=str(home),
        protocol="71-compat", com_introplayed=1, r_fullscreen=0, r_mode=-1,
        r_customwidth=1280, r_customheight=720, r_swapInterval=0, r_device=0, r_picmip=1,
        s_initsound=0, in_mouse=0, in_joystick=0, net_enabled=0, cl_allowDownload=0,
        com_maxfps=0, com_maxfpsUnfocused=0, com_maxfpsMinimized=0, logfile=2, timedemo=1,
        nextdemo="quit", r_fbo=1, r_ext_supersample=0, r_renderScale=4, r_renderWidth=3840,
        r_renderHeight=2160, r_ext_multisample=4 if msaa else 0, r_hdr=int(msaa), r_bloom=int(msaa))
    if len(switches)>31:
        raise ValueError("Too many engine options")
    args = [str(folder/"quake3e-vulkan.x64.exe")]
    for k,v in switches.items():
        args.extend(("+set",k,str(v)))
    return args + ["+demo", DEMO]


def arena(a):
    from command_stream import CommandStream
    from driver_cache import DriverCache
    from native_window import NativeStream, check_receiver
    if a.server_game:
        from arena_host import run_remote
        return run_remote(a)
    folder = a.game_dir.resolve(strict=True)
    if not (folder/"baseoa"/"demos"/DEMO).is_file() or not (folder/"quake3e-vulkan.x64.exe").is_file():
        raise ValueError("Missing Quake3e Vulkan engine or standard OpenArena timedemo")
    video = a.codec == "hevc"
    check_receiver(video)
    with tempfile.TemporaryDirectory(prefix="oa-test-") as tmp, session(a) as (app,channel,gpu,port):
        home = Path(tmp)
        app.update(VKREMOTE_BATCH_LIMIT="4096", VKREMOTE_ASYNC_SUBMIT="1",
                   VKREMOTE_PIGGYBACK_SYNC="1", VKREMOTE_COMMAND_HISTORY=str(int(a.history)),
                   V100_COUNT_FRAMES="1")
        display = NativeStream(channel, video)
        with CommandStream(port,app["VKREMOTE_TOKEN"],True) as relay:
            cache = DriverCache("driver" if a.history else "driver-off", False)
            relay.command_cache = cache
            app["VKREMOTE_SERVER"]=f"{LOOP}:{relay.port}"
            with sp.Popen(arena_args(folder,home,a.msaa), cwd=folder, env=app, stdin=sp.DEVNULL,
                          stdout=sp.DEVNULL,stderr=sp.DEVNULL) as game:
                try:
                    display.attach(game)
                    end = time.monotonic()+600
                    while game.poll() is None:
                        if display.error or relay.error or channel.poll() is not None or time.monotonic()>end:
                            raise RuntimeError("Stopped the test after a receiver, connection or timeout error")
                        with suppress(sp.TimeoutExpired):
                            game.wait(timeout=.2)
                finally:
                    if game.poll() is None:
                        game.terminate()
                        game.wait(timeout=10)
                    display.finish()
            relay.worker.join(timeout=3)
            if game.returncode or display.error or relay.error or relay.worker.is_alive():
                raise RuntimeError("Incomplete test. Check the game, loader and receiver.")
        log = (home/"baseoa/qconsole.log").read_text(encoding="utf-8",errors="replace")
        score = re.findall(r"^3398 frames, [0-9.]+ seconds: ([0-9.]+) fps",log,re.M)
        if (len(score)!=1 or "3840 x 2160" not in log or f"{gpu} (Remote)" not in log
                or ("...using 4x MSAA" in log)!=a.msaa or display.missed or display.frames<3398
                or (a.history and not cache.seq)):
            raise ValueError("No comparable score. The renderer, demo, settings or window could not be verified.")
        return dict(gpu=gpu, game_os="Windows", render="3840x2160", stream="1280x720", codec=a.codec,
                 history=a.history, msaa=4 if a.msaa else 0, engine_fps=float(score[0]),
                 frames=display.frames, missed=display.missed, session_command_bytes=relay.sent,
                 history_requests=cache.seq, **display.cadence(3398))


def main(args):
    a = cli(args)
    if a.action == "probe":
        probe(a)
    elif a.action == "compare":
        from compare import compare
        print(compare(a, arena))
    else:
        print(json.dumps(arena(a), indent=2))


if __name__=="__main__":
    try:
        main(sys.argv[1:])
    except (OSError,ValueError,RuntimeError,sp.SubprocessError) as error:
        sys.exit(f"Test failed. {error}")
