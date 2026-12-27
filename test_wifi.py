"""Offline checks for the public launcher. Never start a game or an SSH client."""
from contextlib import redirect_stderr
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import driver_cache as dc
from native_window import parse_report
import wifi
import prepare_demo
import results
from compare import compare
from command_stream import unbundle
from game_stream import LENGTH


class Tables(unittest.TestCase):
    def test_orders_are_balanced(self):
        perms = set()
        for series in results.SERIES:
            for i in range(len(results.GROUPS)):
                seq = results.order(series,i)
                self.assertEqual(seq,seq[::-1])
                self.assertEqual(seq.count("stock"),2)
                self.assertEqual(seq.count("history"),2)
                if series=="encode":
                    self.assertEqual(seq.count("relay"),2)
                    perms.add(tuple(seq[:3]))
        self.assertEqual(len(perms),6)

    def test_results_reject_game_fps_on_replay_and_missed_frames(self):
        identity = ("replay","standard","uhd","turbo","stock")
        row = dict(zip(results.KEYS,identity))
        row.update({name:"1" for name in results.METRICS})
        row.update({name:"" for name in results.ENCODE})
        row.update(game_fps="",pack_ms="",restore_ms="",frames="3398",intervals="3397",
                   missed="0",verified="0")
        self.assertNotIn("game_fps",results.checked(row,identity))
        for diff in (dict(missed="1"),dict(output_fps="NaN"),dict(game_fps="5"),
                     dict(verified="1"),dict(gpu="101"),dict(over_50="2.5"),dict(reply_ms="")):
            with self.assertRaises(ValueError):
                results.checked(dict(row,**diff),identity)


class Launcher(unittest.TestCase):
    def test_comparison_prints_only_checked_metrics(self):
        label = "lab-host-private"
        def fake(config):
            return dict(gpu=label, game_os="Linux", render="3840x2160", stream="1280x720",
                        codec="jpeg", msaa=0, history=config.history, missed=0, intervals=3397,
                        frames=3401, history_requests=3500 if config.history else 0,
                        host_command_bytes=2**20, engine_fps=100+10*config.history,
                        output_fps=100.1+10*config.history,median_ms=9.4,p95_ms=14,max_ms=80)
        with patch.object(wifi,"WIN",True), redirect_stderr(io.StringIO()):
            args=wifi.cli(["compare","--ssh",label,"--server-game","games/arena"])
            for reverse in (False, True):
                args.reverse=reverse
                order=[]
                def run(config):
                    order.append(config.history)
                    return fake(config)
                out=compare(args,run)
                self.assertIn("+10.0%",out)
                self.assertIn("| Mean | off | 100.00 | 100.10 | 14.00 | 1.00 |",out)
                self.assertNotIn(label,out)
                self.assertNotIn(args.server_game,out)
                self.assertEqual(order,[reverse,not reverse,not reverse,reverse])
                self.assertEqual(args.action,"compare")
            for error in (dict(missed=1),dict(intervals=3),dict(frames=1),
                          dict(engine_fps=float("nan")),dict(p95_ms=0),
                          dict(codec="hevc"),dict(history_requests=0),dict(output_fps=2)):
                with self.assertRaises(ValueError):
                    compare(args,lambda a:dict(fake(a),**error))
            for bad in (["compare","--history"],["arena","--reverse"]):
                with self.assertRaises(SystemExit):
                    wifi.cli(bad+["--ssh",label,"--server-game","games/arena"])

    def test_bad_demo_is_never_extracted_or_overwritten(self):
        with tempfile.TemporaryDirectory() as tmp:
            data = Path(tmp)/"baseoa"
            data.mkdir()
            demo = data/prepare_demo.DEMO
            with zipfile.ZipFile(data/"pak6-patch088.pk3", "w") as archive:
                archive.writestr(prepare_demo.DEMO, b"wrong")
            with self.assertRaises(ValueError):
                prepare_demo.prepare(tmp)
            self.assertFalse(demo.exists())
            demo.parent.mkdir()
            demo.write_bytes(b"existing")
            with self.assertRaises(ValueError):
                prepare_demo.prepare(tmp)
            self.assertEqual(demo.read_bytes(), b"existing")

    def test_scoped_destination_and_both_loopback_ends(self):
        a=wifi.cli(["probe","--ssh","my-gpu"])
        cmd=wifi.ssh_args(a.ssh,51000,51234,wifi.settings(a))
        self.assertIn("StrictHostKeyChecking=yes",cmd)
        self.assertIn("ForwardAgent=no",cmd)
        self.assertIn("127.0.0.1:51000:127.0.0.1:51234",cmd)
        self.assertEqual(cmd[-2],"my-gpu")
        self.assertNotIn("TOKEN",cmd[-1])
        self.assertNotIn("-g",cmd)

    def test_no_shell_in_user_input(self):
        with redirect_stderr(io.StringIO()):
            for name in ("", "-oProxyCommand=command", "a;cmd", "a b", "a@b", "host/other"):
                with self.assertRaises(SystemExit):
                    wifi.cli(["probe","--ssh",name])
            with self.assertRaises(SystemExit):
                wifi.cli(["probe","--ssh","test","--history"])
        for bad in (-1, 0, "33100", 65536):
            with self.assertRaises(ValueError):
                wifi.ssh_args("test",bad,51234,{})
        with self.assertRaises(ValueError):
            wifi.ssh_args("test",51000,51234,{"X":"1;cmd"})

    def test_fresh_environment(self):
        with patch.dict("os.environ",{"VKREMOTE_TOKEN":"discard", "V100_OA_CACHE":"driver",
                                      "VK_ICD_FILENAMES":"old","PATH":"keep"}, clear=True):
            self.assertEqual(wifi.clean(),{"PATH":"keep"})

    def test_remote_project_is_below_home(self):
        for bad in ("..", "../outside", "/absolute", "ok//test", "bad?", "bad\\name",
                    "dir/.hidden", "a;echo", "$HOME/a", "a b", "a\n", "a/"*101):
            with self.subTest(path=bad), self.assertRaises(ValueError):
                wifi.ssh_args("test",51000,51234,{},project=bad)
        with patch.object(wifi, "WIN", True):
            a=wifi.cli(["arena","--ssh","my-gpu","--project","projects/demo",
                        "--server-game","games/arena","--codec","turbo","--gpu","1"])
        config=wifi.settings(a)
        self.assertEqual(config["V100_OA_CACHE"],"0")
        self.assertEqual(config["VULKAN_WIFI_INDEX"],"1")
        cmd=wifi.ssh_args(a.ssh,51000,51234,config,a.project,False)
        self.assertNotIn("-L",cmd)
        self.assertIn("ClearAllForwardings=yes",cmd)
        self.assertIn('/projects/demo/target/release/v100-session"',cmd[-1])

    def test_private_manifest(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            lib = path / wifi.ICD
            with patch.dict("os.environ",{"VKREMOTE_COMMAND_HISTORY":"1","VK_DRIVER_FILES":"old"}):
                env=wifi.client_env(path,lib,41234,"test-placeholder")
                self.assertEqual(env["VKREMOTE_SERVER"],"127.0.0.1:41234")
                self.assertNotIn("VKREMOTE_COMMAND_HISTORY",env)
                self.assertEqual(env["VK_DRIVER_FILES"],env["VK_ICD_FILENAMES"])
                raw=Path(env["VK_DRIVER_FILES"]).read_text(encoding="utf-8")
                self.assertNotIn("test-placeholder",raw)
                self.assertEqual(json.loads(raw)["ICD"]["library_path"],str(lib))

    def test_exact_ready_message(self):
        from types import SimpleNamespace
        def greet(raw):
            channel=SimpleNamespace(stdout=io.BytesIO(raw))
            return wifi.ready(channel,44444)
        self.assertEqual(greet(b"V100_READY 44444 Example GPU\n"),"Example GPU")
        for raw in (b"",b"V100_READY 44445 GPU\n",b"V100_READY 44444 \n",b"V100_READY 44444 GPU\0\n"):
            with self.assertRaises(RuntimeError):
                greet(raw)

    def test_probe_rejects_local_fallback_and_omits_raw_paths(self):
        from subprocess import CompletedProcess
        wifi.check_probe(CompletedProcess([],0,b"GPU 1 (Remote)",b""),"GPU 1")
        with self.assertRaisesRegex(RuntimeError, "did not enumerate"):
            wifi.check_probe(CompletedProcess([],0,b"GPU 1",b"15776"),"GPU 1")
        for code in (577,4551):
            error = f"loader error {code} at private_path".encode()
            with self.assertRaisesRegex(RuntimeError,str(code)) as ctx:
                wifi.check_probe(CompletedProcess([],1,b"",error),"GPU 1")
            self.assertNotIn("private_path", str(ctx.exception))

    def test_fixed_timedemo_and_isolated_cache(self):
        with patch.object(wifi,"WIN",True):
            cfg=wifi.cli(["arena","--ssh","home-lab","--game-dir","game","--history","--msaa"])
        params=wifi.settings(cfg)
        self.assertEqual(params["V100_OA_CACHE"],"driver")
        self.assertEqual(params["V100_OA_FLIGHT"],"2")
        self.assertEqual(params["V100_OA_MSAA"],"4")
        arg=wifi.arena_args(Path("game"),Path("home"),True)
        self.assertLessEqual(arg.count("+set"),31)
        self.assertEqual(arg[-2:],["+demo",wifi.DEMO])
        for option in ("cl_allowDownload","net_enabled","in_mouse","r_swapInterval"):
            self.assertEqual(arg[arg.index(option)+1],"0")
        self.assertEqual(arg[arg.index("r_renderWidth")+1],"3840")
        self.assertEqual(arg[arg.index("r_customwidth")+1],"1280")

    def test_handoff_of_one_checked_packet_without_recompression(self):
        packet=dc.HEADER.pack(0xc000001c, b"VCZ3",1,0,8192,0)+b"test"
        output=[]
        stream=dc.DriverCache("driver",False)
        self.assertEqual(stream.transmit(packet,0,output.append),len(packet))
        self.assertEqual(output,[packet])
        with self.assertRaises(ValueError):
            stream.transmit(packet,0,output.append)
        with self.assertRaises(ValueError):
            dc.DriverCache("driver-off",False).transmit(packet,0,output.append)

    def test_exact_fence_keys(self):
        first,second,expected=[LENGTH.pack(1)+bytes([i]) for i in range(3)]
        data=b"VW01"+first+second+expected
        self.assertEqual(unbundle(data),(first,second,frozenset([expected])))
        for bad in (data[:-1], data+expected, b"VW01", b"XXXX"+data[4:]):
            with self.assertRaises(ValueError):
                unbundle(bad)

    def test_receiver_summary(self):
        summary=dict(version=1,frames=2,missed=0,video_bytes=3900,decode_ns=1,
                     blit_ns=1,ready_us=[1,234])
        self.assertEqual(parse_report(json.dumps(summary)),summary)
        for diff in (dict(ready_us=[100,93]),dict(ready_us=[]),dict(frames=-1),dict(version=99)):
            with self.assertRaises(ValueError):
                parse_report(json.dumps(dict(summary,**diff)))


if __name__=="__main__":
    unittest.main()
