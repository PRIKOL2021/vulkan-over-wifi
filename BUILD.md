# Build and run

The easiest test uses only [the CPU example](README.md#try-it-on-a-cpu). The two-machine test is an offline OpenArena benchmark. Use a normal user account and trusted machines. Nothing here needs a system-wide ICD install or a public port.

## Prerequisites

- On both machines use the same revision of this checkout. Use Python 3.10+ and a recent stable Rust toolchain with Cargo, a C compiler and linker. The lab used Rust 1.100.1, Linux x86-64 and Windows x64. The Python launcher uses the standard library.
- Linux needs a working Vulkan installation with its vendor driver and `vulkaninfo`, X11/XCB development libraries, `xvfb-run`, `xauth` and an SSH server for remote runs. The relevant Debian development packages include `libx11-dev`, `libxcb1-dev` and `libx11-xcb-dev`. Use an existing graphics-capable user session or a machine with headless Vulkan support.
- Windows needs OpenSSH Client and the built receiver for the selected codec. The CPU JPEG path is the simplest to build. A game running on Linux does not require the Windows ICD. For the Windows Vulkan probe you also need a Vulkan loader and `vulkaninfo.exe` on PATH.
- For SSH use a dedicated, preconfigured host alias, called `gpu-lab` below. Configure its host, user, port and identity in your own OpenSSH config. Verify the host key independently and test `ssh -o BatchMode=yes gpu-lab true` first. The launcher rejects unknown host keys. Do not save your config, key files, or host fingerprints in this checkout.

## Linux build

Run the following inside `~/vulkan-over-wifi` on the Linux GPU host. A different checkout below the remote home is allowed, for example `--project projects/vulkan-over-wifi`. Use plain directory names without spaces for remote paths.

```sh
vulkaninfo --summary
cargo build --locked --release -p vkremote-icd -p vkremote-server
xvfb-run -a -s '-screen 0 1280x720x24 -nolisten tcp' python3 -EBs wifi.py probe --local
```

The second Vulkan listing goes through a temporary ICD manifest. A successful probe prints the selected device with `(Remote)` appended. If necessary use `--gpu 1` to select a different Linux Vulkan device. The client always sees the one device selected by the server.

For a **Linux client on a second machine**, build `vkremote-icd` there and try `python3 -EBs wifi.py probe --ssh gpu-lab` in its graphical session. The probe opens a loopback-only SSH forward with a short-lived session token. The included viewer targets Windows.

## OpenArena on Linux with a Windows viewer

1. Obtain [OpenArena 0.8.8](https://sourceforge.net/projects/oarena/files/) and the Linux x86-64 Vulkan executable from [Quake3e](https://github.com/ec-/Quake3e/releases). Follow the license terms of both projects. This repository includes neither game data nor an engine binary.
2. On the host, place `quake3e-vulkan.x64` and the `baseoa` directory with all nine original PK3 files together in `~/OpenArena`. The executable must be runnable by the SSH account. Keep this dedicated game directory free of mods.
3. From the Linux checkout, run `python3 -B prepare_demo.py ~/OpenArena`. This reads `demos/demo088-test1.dm_71` from `baseoa/pak6-patch088.pk3`, checks the expected SHA-256 and copies just that recording. It leaves an existing different file untouched.
4. On Windows in the checkout, build the Rust JPEG receiver. With a native x64 Rust toolchain and its linker installed, run the following in PowerShell.

```powershell
cargo build --locked --release --manifest-path receiver/Cargo.toml
python -B -m unittest -q test_wifi
python -B wifi.py compare --ssh gpu-lab --server-game OpenArena
```

`compare` does four runs with history off, on, on, off. It prints a Markdown table suitable for an issue, omitting GPU names, hostnames, file paths and credentials. Use `--reverse` for the opposite sequence. For a single JSON record run `python -B wifi.py arena --ssh gpu-lab --server-game OpenArena` with or without `--history`.

Each launch starts a new Linux game under Xvfb and a Windows viewer. The host needs enough GPU memory for the 3840 × 2160 render targets. The Windows window must be able to display all 1280 × 720 pixels. Do not minimize, resize or close it partway through. The mouse, audio, multiplayer and game downloads are disabled for the timedemo. A failure exits with an error and should be reported as a failure.

`engine_fps` is the game's timedemo score over 3,398 frames. `output_fps` and `p95_ms` use the last 3,397 presentation intervals. `frames` and `host_command_bytes` include startup. `missed` must be zero. `history_requests` should increase only with `--history`. To compare fairly, alternate runs in A–B–B–A order and repeat at least once with the starting order reversed. Compare like-for-like render settings and codecs.

The checkout on the host also works if you cross-compile the receiver from Linux. Use the Rust target `x86_64-pc-windows-gnu` and the corresponding MinGW-w64 tools. Run the same Cargo command with `--target x86_64-pc-windows-gnu` and put the resulting `v100-receiver.exe` in `receiver/target/release/` on the laptop. Run only binaries you built and trust.

## Optional render and codec settings

- Add `--msaa` to both runs for the heavier render profile with 4× MSAA, RGBA16 and bloom. Without this option all three are off.
- `--codec jpeg` is the default CPU path and works with the ordinary Linux build.
- `--codec turbo` uses libjpeg-turbo on the host and the same Windows JPEG receiver. This requires the optional host build below.
- `--codec hevc` adds NVIDIA NVENC on the host and a separate NVDEC receiver on Windows. The reference setup used a Tesla V100 and a GTX 1050 Ti. Having a Vulkan driver alone does not establish support for either codec engine.

The optional Linux build currently targets an x86-64 Debian-style library layout. It uses `cc` and `ar`, libjpeg-turbo development files including `libturbojpeg.a`, FFmpeg 7 development files with `libavcodec.so.61` and `libavutil.so.59`, and `libyuv.so.0`. Set `VULKAN_WIFI_SDK` to a prefix with `include/` and `lib/x86_64-linux-gnu/` if these are outside `/usr`. The matching shared libraries must also be available to the runtime loader. Review [the build script](crates/server/build.rs) before adapting another distribution.

```sh
cargo build --locked --release --bin v100-session --features vkremote-server/codec-lab,vkremote-wire/frame-decode
```

For the optional HEVC receiver use Linux with MinGW-w64 and the Rust GNU Windows target. Point `NV_CODEC_HEADERS` at an include directory containing `ffnvcodec/` from [nv-codec-headers](https://github.com/FFmpeg/nv-codec-headers). The native video shim currently builds for this cross target only.

```sh
export NV_CODEC_HEADERS=/usr/include
cargo build --locked --release --manifest-path video/Cargo.toml --target x86_64-pc-windows-gnu
```

Place `video/target/x86_64-pc-windows-gnu/release/v100-video.exe` at `video/target/release/v100-video.exe` on Windows. The experimental Intel QSV source needs different headers and runtime support. It is outside this benchmark.

## Experimental Windows game path

This is the path where Vulkan commands also cross Wi-Fi. On your own Windows development system build the ICD and try the probe before installing any game files.

```powershell
cargo build --locked --release -p vkremote-icd
python -B wifi.py probe --ssh gpu-lab
```

If Windows blocks the library, stop here and leave the security policy enabled. You can still run the Linux-game test. A successful probe establishes enumeration only. For a test with an allowed build, prepare the same data with the Windows Quake3e Vulkan executable `quake3e-vulkan.x64.exe` and the Windows JPEG receiver described above.

```powershell
python -B prepare_demo.py .\OpenArena
python -B wifi.py arena --ssh gpu-lab --game-dir .\OpenArena
python -B wifi.py arena --ssh gpu-lab --game-dir .\OpenArena --history
```

On this path the JSON field `session_command_bytes` covers commands before SSH framing. Report the two paths separately. We have not verified a complete game run with the updated Windows DLL.

## Reference data

The following SHA-256 values identify the original files used in the lab. Quake3e release downloads can change. If a binary differs, state its version in your report.

| File | SHA-256 |
| --- | --- |
| `openarena-0.8.8.zip` | `5a8faf7f5b51f351b0a1618c06b6b98a5f1a6758f1d39818de2c87df2a0bac4a` |
| `quake3e-linux-x86_64.zip` | `6b4b3753bf856da450cf0b4f678655a416eda8170c39acadac4e22650d68ae45` |
| `quake3e-windows-mingw-x86_64.zip` | `824fb2a099c782739ca2c30f204af396147e46a878aac1bfd6af722931ddf673` |
| `demo088-test1.dm_71` | `a939cef30d41e78d552785cfd6f0f9f6a42defe05fdfbf6dd84bd943b49c718b` |
