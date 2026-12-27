# Vulkan over Wi-Fi

An experimental Rust Vulkan driver and Linux renderer derived from [rover-001/gpu-mesh](https://github.com/rover-001/gpu-mesh/tree/6e8f92cf50d4098179854c2670aad0814ecb341d). The goal is to run a Vulkan application on a laptop, execute its graphics commands on a Linux GPU and return the picture over a private network.

[Use cases](USE_CASES.md) · [Build and run](BUILD.md) · [Compatibility and failed launches](COMPATIBILITY.md) · [Measurements](BENCHMARKS.md) · [Contribute](CONTRIBUTING.md) · [MIT](LICENSE)

## What could you use it for?

**A shared GPU for a small design office** is one direction we want to explore. Imagine one artist checking a material from a laptop while a colleague submits an animation from another desk. They could keep working on their own machines while a server schedules the GPU work. A busy card still has a queue. The useful question is how quickly a short preview can get through a long render.

| Who | What to try | Status |
| --- | --- | --- |
| Design team | Send final renders to a shared worker and reserve time for previews | Proposal. Job scheduling and user isolation are missing. |
| Laptop owner | Watch a Linux GPU render a fixed OpenArena scene over Wi-Fi | Tested with a Windows viewer. The GPU rendered at 4K and returned 720p video. |
| Vulkan developer | Probe a remote device and check which calls an application needs | Device enumeration tested. Application support varies. |
| Teacher or student | Compare partial buffer updates with fully changing data | Runnable on a CPU without a GPU server. |

The current prototype supports a single trusted session. Only use it on machines you control.

[Explore the office workflow](USE_CASES.md) · [Suggest a use case](https://github.com/PRIKOL2021/vulkan-over-wifi/issues/new?template=workload.yml) · [Share a test result](https://github.com/PRIKOL2021/vulkan-over-wifi/issues/new?template=report.yml)

## Can I play a Windows game on the remote GPU?

**OpenArena worked on a Tesla V100 with an earlier Windows client. Roblox Player did not use the V100.** In both the unsigned and self-signed Roblox tests, loading our Vulkan DLL failed with Windows [signature verification error 577](https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--500-999-). The game opened using Direct3D 11 on the laptop's GTX 1050 Ti. We observed zero remote frames.

A separate test of a preliminary Windows DLL with upload history stopped at `vulkaninfo` with error 4551 and [Code Integrity event 3077](https://learn.microsoft.com/en-us/windows/security/application-security/application-control/app-control-for-business/operations/event-id-explanations). We have no Windows game FPS for the revised DLL. For a working test today, run [OpenArena on Linux with the Windows viewer](BUILD.md#openarena-on-linux-with-a-windows-viewer). Read the [test matrix](COMPATIBILITY.md) before building. Keep OS and game protections enabled.

## Try it on a CPU

How much of a moving scene's upload can we reuse? The driver keeps a short history of bytes sent to GPU memory. Every draw still runs. This works even when no two complete images match.

Run these commands from the checkout with Rust, Cargo and a C compiler.

```sh
cargo test --locked --release -p vkremote-wire --lib history::
cargo run --locked --release -p vkremote-wire --example history
```

No GPU, SSH account or game is needed for this experiment. [The example](crates/wire/examples/history.rs) sends 128 synthetic uploads of 384 KiB per case and checks every decoded byte. When only 4 KiB change, our run saved 98.16% of the bytes. When the entire upload changes, the history format **adds** 0.01%. The timing columns measure encoding on your CPU. These are synthetic inputs. See [the game measurements](BENCHMARKS.md) for a different workload.

## What you can run

| Path | Status |
| --- | --- |
| CPU loopback in memory | Compare ordinary and history encoding with no Vulkan setup. |
| Linux Vulkan probe | Enumerate a GPU through a temporary process-local ICD manifest. |
| Linux OpenArena → Windows viewer | Tested on a Tesla V100. GPU commands stay on Linux. Video and acknowledgements travel over SSH. |
| Windows OpenArena → Linux GPU → Windows viewer | Experimental. Earlier client confirmed. The current DLL cross-compiles on Linux. Its loader exports were checked, but it has not been run on Windows. |

The included game launcher runs **one offline timedemo**. The Linux game can run without loading a new driver on Windows. The setup is specific to the tested Vulkan command subset. It does not install a system display adapter, provide CUDA to Windows applications or support protected games. Keep OS security settings enabled.

## What did history change?

In the standard OpenArena scene with 4× MSAA and TurboJPEG, the Windows laptop delivered **42.29 → 54.33 frames/s** when we replaced relay recompression with one compression pass. That is a replay of identical Vulkan requests with real GPU work and video return. It excludes game simulation. In the live Linux game the same profile went from **88.15 → 91.25 FPS** versus stock, with the two pairs disagreeing on the direction. Another live workload slowed down.

The [84-run study](BENCHMARKS.md) separates all three paths and includes unsuccessful comparisons. Recalculate the tables offline with `python -B results.py --check`.

## What changed here

The upstream project provides the Vulkan ICD, protocol types and implementation of Vulkan requests on the host. This repository carries a focused subset of that work. This experiment adds the OpenArena path, command batching and fence handling, bounded in-flight frames, video return and Win32 receivers, and opt-in compression history for memory uploads. It also includes a small launcher for running and comparing tests on another machine.

```text
Application → per-process Vulkan ICD → command stream → Linux Vulkan GPU
                                                              │
Windows window ← Rust receiver ← JPEG or HEVC over SSH ← 1280 × 720
```

On the Linux game path the top row runs entirely on Linux. With a Windows game the commands also cross SSH. The renderer works internally at 3840 × 2160 for this benchmark. The client receives the downscaled image. Read [how the transport works](PROTOCOL.md) before changing the wire format.

## Useful contributions

- Run the CPU example on another architecture and post the three CSV rows.
- Repeat the [standard timedemo](BUILD.md#openarena-on-linux-with-a-windows-viewer) on another GPU. Include unsuccessful runs and slow frame intervals.
- Test a policy-compliant Windows build on your own development machine, or measure which uploads benefit from history before adding heuristics.

Open an [issue](https://github.com/PRIKOL2021/vulkan-over-wifi/issues) with a small, anonymized result or fork the code and send a pull request. [Contribution notes](CONTRIBUTING.md) list the checks and review criteria. Please use trusted endpoints only and read [the security notes](SECURITY.md) first.

## Credits and scope

This is an independently maintained derivative of [gpu-mesh](https://github.com/rover-001/gpu-mesh#license), with credit retained in [LICENSE](LICENSE). No affiliation with the upstream maintainers, Khronos, NVIDIA or any game publisher is implied. Supply your own game files, drivers and optional codec libraries. Dependencies keep their respective licenses. See [receiver notices](receiver/THIRD_PARTY.txt) and [video notices](video/THIRD_PARTY.txt).
