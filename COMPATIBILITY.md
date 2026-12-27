# Game compatibility and failed launches

A game can open normally after failing to load the remote driver. We checked both the renderer selected by the application and evidence of presentation on the server. An FPS counter on its own cannot identify the GPU.

## What we observed

These observations are from one Windows x64 laptop, a Linux Tesla V100 host and several different DLL builds. The tests below are historical. The repository ships source code and no signed binaries.

| Application | Client or build | Observed result |
| --- | --- | --- |
| Vulkan Tools, `vulkaninfo` | Earlier Windows ICD | Listed the remote Tesla V100. A separate enumeration included the laptop's Intel UHD 630 and GTX 1050 Ti as well. |
| `vkcube` and `vkcubepp` | Earlier Windows ICD | The Vulkan samples submitted work to the V100 and returned moving images. |
| OpenArena 0.8.8 with Quake3e Vulkan | Earlier working Windows ICD | The game ran on Windows, the V100 executed commands and the laptop received the image. A recorded demo and an offline bot match worked. |
| Roblox Player 0.751, Windows x64 | Earlier unsigned ICD | The loader returned 577. Vulkan instance creation failed. The game used local Direct3D 11 on the GTX 1050 Ti. No remote frames. |
| Roblox Player, repeat | Self-signed test copy of the same ICD | The loader again returned 577. The game again fell back to the local GTX. No remote frames. |
| Roblox Player, local control | Native laptop Vulkan driver | The application selected Vulkan on the GTX 1050 Ti. This establishes that the local driver worked in this test. |
| `vkcube`, matched control | Original DLL and its self-signed copy | At 500 × 500 the original completed 90 of 90 frames on the V100. The self-signed copy returned 4551 before the first frame. |
| `vulkaninfo` and `vkcube` | Self-signed test copy | Windows recorded Code Integrity event 3077 for the blocked file. |
| `vulkaninfo` | Separate preliminary ICD with upload history | Error 4551 and a matching Code Integrity event 3077. Testing stopped before trying a game with that build. |
| OpenArena with upload history | Revised Linux ICD and Windows receiver | The standard and bot recordings completed on Linux. Video returned to Windows. See [measurements](BENCHMARKS.md). |
| Revised Windows ICD with upload history | Linux cross-build for `x86_64-pc-windows-gnu` | Type checking and linking succeeded. All three Vulkan ICD loader entry points were present in the DLL export table. Loading and game performance on Windows remain unverified. |

## What signing did and did not establish

[Windows error 577](https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--500-999-) means digital signature verification failed. The test copy carried an Authenticode signature, but the certificate chain ended at an untrusted root. The test did not install a certificate or change the Windows trust store. The self-signed copy did not solve the loading problem.

[Event 3077](https://learn.microsoft.com/en-us/windows/security/application-security/application-control/app-control-for-business/operations/event-id-explanations) records a block by an enforced Windows application control policy. We observed that event for the Vulkan tools. We did **not** find a matching 3077 event for Roblox Player. We cannot identify which protection component rejected the Player DLL from error 577 alone. In particular, we cannot conclude that the game specifically detected a remote GPU.

Microsoft describes [trusted signing providers for Smart App Control](https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/code-signing-for-smart-app-control). Roblox has also [discussed stricter signing requirements](https://devforum.roblox.com/t/roblox-security-changes-break-nvidia-ansel-vulkan-layer-support/3601172/19). We have no result with a publicly trusted release signature. A certificate alone cannot guarantee acceptance by every application or support for its graphics features. The included launcher targets offline OpenArena only.

## Other limitations

The user-mode Vulkan DLL in this project is separate from a Windows kernel display driver. The live tests of the portable launcher used the repository's Linux code and previously tested Windows receiver builds. The Windows ICD and receivers were also cross-compiled for a build check. We did not run the newly linked files on Windows.

- The ICD handles a subset of Vulkan in a selected process. It does not install a Windows display adapter or implement Direct3D, OpenGL, CUDA, or a 32-bit Windows client. A game switching to Direct3D will render elsewhere.
- The demonstrated streaming path uses a windowed 1280 × 720 viewer. Rendering at 4K on the V100 does not deliver 4K video to the laptop. Exclusive fullscreen and arbitrary multi-window applications have not been validated.
- Minimized or partially unavailable drawing surfaces make performance results unreliable. The Linux-game viewer checks the entire drawing region. A failed check ends the run. Keep the viewer open during the test.
- Network round trips, serialization, GPU work, image encoding, decoding and presentation all affect performance. A low GPU percentage alone does not identify a bottleneck.
- The protected game test produced **no Roblox FPS result on the V100**. The frame rate limit in a game menu and local FPS readings are unrelated to successful remote rendering.

If Windows blocks a build, leave security policy enabled. Report the application version, OS, stage of failure, error number, selected graphics API and whether any remote frames were observed. Redact personal paths and never post full application logs or private credentials. A supported signing and release process, broader Vulkan coverage and independent tests on other hardware are open areas for contributions.
