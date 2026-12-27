# OpenArena measurements

**Which part gets faster when the driver uses upload history?** There are three separate experiments. Only the first reports live game FPS with the new ICD. Neither replay is a measurement of a Windows application using that new DLL.

[All scored runs](runs.csv) · [Recalculate the tables](results.py) · [Try your hardware](BUILD.md#openarena-on-linux-with-a-windows-viewer)

```sh
python -B results.py --check
python -B results.py
```

The first command validates the 84 per-run records, including the prescribed order, frame counts, positive timings and cache mode, then matches the tables below. The second prints them. This is a consistency check on published data. The game, frame buffers, recorded Vulkan commands, original private logs and the lab's SSH settings are excluded.

## Test setup

- **Linux** used a Ryzen 7 5700X and Tesla V100-SXM2-16GB. **Windows** used a Core i5-8300H and a GeForce GTX 1050 Ti. The laptop was connected via Wi-Fi. All traffic between machines went through SSH.
- OpenArena 0.8.8 and Quake3e Vulkan ran the standard `demo088-test1.dm_71` timedemo with 3,398 scored frames or a locally recorded moving bot match on `dm6ish` with 1,661. The public launcher includes support for the standard recording. The custom recording is excluded.
- Both profiles rendered at 3840 × 2160 on the V100 and streamed 1280 × 720 to Windows. `ultra` enabled 4× MSAA, RGBA16 and bloom together. `uhd` disabled all three. No single effect can be isolated from that profile comparison.
- TurboJPEG used quality 76 and CPU decoding. HEVC used NVENC preset P1 on the V100 with a target of 24 Mbit/s at 60 fps, then NVDEC on the GTX. The timedemo was uncapped. The observed traffic depends on the actual rate.
- Each configuration allowed two outstanding images and up to 4,096 commands per batch. Confirmation of completed work could travel with an earlier reply. The receiver reported ready times after drawing to the viewer. This measures neither the refresh rate of the panel nor input-to-photon latency.
- The viewer had to retain its entire 1280 × 720 drawing area. A preliminary implementation could report successful writes to an empty clipping region. Those pilot runs were discarded. We switched to a single native window, checked the full region throughout each run and separately sampled motion at three points in the bot match for both codecs and cache states.
- The laptop was in regular use with background applications open. One prepared replay stopped after 2,048 presentations when its viewer was minimized. We repeated that entire group with a fresh capture. Aborted runs are excluded. Wi-Fi counters include unrelated traffic. Use `command_kib` to compare the protocol itself.
- In the laptop compression series, the server failed its readiness check before the second run of one group. We excluded that incomplete group and restarted all six runs from a new capture. Slow results were retained.

## Three different paths

1. **Live Linux.** The game, Rust ICD and Vulkan server ran on the same host. The video went to a Windows receiver. The stock and history modes used the same build. The command sizes in this series describe a **local** stream on the server.
2. **Prepared replay.** For each group an earlier working Windows ICD ran the game. A lab harness kept the test's command records and response digests in memory after the handshake. Rust decoded the requests, checked canonical serialization, generated both wire formats and verified round-trip equality. The laptop sent each prepared stream over Wi-Fi. The Linux GPU performed real Vulkan work and video returned to Windows. Game logic, serialization and compression were excluded from replay time.
3. **Laptop compression.** A separate Windows capture was prepared for each group. A bounded background queue restored raw upload bytes from that run. Native Zstandard 1.5.7 through the Python extension on the laptop performed compression during playback. Each newly generated upload was compared byte for byte with the Rust reference before transmission. Other commands were replayed unchanged. This test includes queue waits and verification, but excludes simulation, Vulkan API calls and serialization in the game. The check compared every server reply with the original trace.

`stock` compresses each eligible upload independently. `relay` first performs the stock encoding and then decompresses and recompresses with history at the relay. Some transfer can overlap the second pass. `history` compresses once with a persistent window, using the [VCZ3 format](PROTOCOL.md). The first two series compare only stock and history.

The tested lab build and this public subset share the upload writer and core decoding logic. The public release adds portable launchers, stricter session defaults and ordinary-message size limits. Use the included launcher for a new comparison with your hardware. The replay series is historical lab data. The public launcher does not record application commands.

## Results

A row shows the arithmetic mean of two runs per mode. The two-mode trials alternate A–B–B–A and B–A–A–B by workload. The three-mode trials use all six starting permutations across the six groups, followed by the reverse of each permutation. P95 is the mean of two within-run 95th percentiles. Lower is better for P95 and bytes per interval. Percentages use unrounded means.

<!-- measured-rows -->
### Live Linux game · engine FPS

67,656 scored frames, zero missed.

| Demo | MSAA | Video | Stock → history | Change | Command KiB/interval | P95 ms |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| standard | 4× | TurboJPEG | 88.15 → 91.25 | +3.5% | 265.4 → 125.6 | 15.81 → 16.73 |
| standard | 4× | HEVC | 88.75 → 94.75 | +6.8% | 265.4 → 125.7 | 15.35 → 14.05 |
| standard | off | TurboJPEG | 126.65 → 143.45 | +13.3% | 265.3 → 125.6 | 11.15 → 9.58 |
| standard | off | HEVC | 150.75 → 171.80 | +14.0% | 265.3 → 125.7 | 11.54 → 8.61 |
| dm6ish | 4× | TurboJPEG | 165.95 → 167.65 | +1.0% | 41.2 → 10.1 | 8.12 → 7.98 |
| dm6ish | off | HEVC | 213.95 → 198.30 | -7.3% | 41.3 → 10.2 | 6.72 → 7.74 |

### Prepared Windows commands · receiver frames/s

67,656 scored frames, zero missed.

| Demo | MSAA | Video | Stock → history | Change | Command KiB/interval | P95 ms |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| standard | 4× | TurboJPEG | 55.93 → 65.78 | +17.6% | 266.3 → 125.9 | 28.22 → 22.11 |
| standard | 4× | HEVC | 58.14 → 71.67 | +23.3% | 266.3 → 125.9 | 26.46 → 18.89 |
| standard | off | TurboJPEG | 73.12 → 95.28 | +30.3% | 266.1 → 125.8 | 23.14 → 15.92 |
| standard | off | HEVC | 81.32 → 108.72 | +33.7% | 266.1 → 125.9 | 22.28 → 15.35 |
| dm6ish | 4× | TurboJPEG | 94.39 → 115.67 | +22.6% | 41.1 → 10.0 | 18.14 → 11.88 |
| dm6ish | off | HEVC | 148.26 → 165.55 | +11.7% | 41.0 → 10.0 | 10.23 → 8.78 |

### Windows laptop compression · receiver frames/s

101,484 scored frames, zero missed.

| Demo | MSAA | Video | Stock | Relay | History | vs relay | vs stock | P95 ms, relay → history |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| standard | 4× | TurboJPEG | 40.77 | 42.29 | 54.33 | +28.5% | +33.3% | 36.61 → 27.29 |
| standard | 4× | HEVC | 42.76 | 44.70 | 56.58 | +26.6% | +32.3% | 34.11 → 25.11 |
| standard | off | TurboJPEG | 43.71 | 47.29 | 69.00 | +45.9% | +57.9% | 34.21 → 23.57 |
| standard | off | HEVC | 53.30 | 54.19 | 78.74 | +45.3% | +47.7% | 31.75 → 20.22 |
| dm6ish | 4× | TurboJPEG | 93.39 | 94.14 | 105.37 | +11.9% | +12.8% | 14.16 → 12.35 |
| dm6ish | off | HEVC | 130.11 | 128.38 | 144.81 | +12.8% | +11.3% | 11.39 → 9.51 |
<!-- end-measured-rows -->

## Interpretation

The laptop compression comparison is the closest test of replacing the earlier relay. The new path was faster than the relay in both halves of all six groups. In the standard scene with MSAA and TurboJPEG, stock used 266.26 KiB per interval. Relay and direct history used 125.92 and 125.77 KiB. The two history paths moved almost the same amount of data, while their combined encoding and repacking work dropped from about 8.54 to 2.67 ms per interval. This is consistent with the gain coming from less CPU work.

Zero missed frames does not imply smooth playback. In the standard scene with HEVC and no MSAA, direct history still averaged 15 pauses longer than 100 ms per run. These trials cannot separate all causes of long pauses or predict the frame rate of a Windows game with the new DLL.

History reduced upload bytes even while the camera moved. In the live Linux test, both stock-to-history pairs improved in the standard scene without MSAA, while both pairs slowed down in the bot match with HEVC. The two heavier TurboJPEG runs in the standard scene disagreed about the direction. Lower command traffic alone cannot establish that a game will get faster. The two samples also leave variation in Wi-Fi, GPU clocks and other work on both machines. Avoid adding percentages across experiments.

## CSV units

| Fields | Meaning |
| --- | --- |
| `source`, `demo`, `render`, `codec`, `mode` | Configuration key. Rows remain in the order of the test plan. |
| `frames`, `intervals`, `missed` | Timedemo frames, differences between adjacent ready times, failed presentations. Loading frames are excluded. |
| `game_fps`, `output_fps` | Live engine result when available, and receiver intervals per second. Blanks are unmeasured values. |
| `median_ms`, `p95_ms`, `max_ms`, `over_50`, `over_100` | Within-run intervals in ms and counts of intervals above the two thresholds. |
| `command_kib`, `verified`, `rpcs` | Command KiB before SSH per scored interval, acknowledged history records in the scored range and mean command round trips per interval. |
| `pack_ms`, `restore_ms` | Time per interval in the Linux history writer when instrumented and server decoding when available. |
| `prepare_ms`, `reply_ms`, `service_ms`, `encode_ms` | Mean preparation, command exchange, server processing and **video** encoding times, in ms. Work overlaps. |
| `cpu_encode_ms`, `extra_relay_ms`, `wait_raw_ms`, `verify_ms`, `computed` | Laptop compression experiment only. Mean first compression, additional re-encoding, queue wait and byte verification in ms per interval, plus the number of encoded uploads. |
| `tx`, `rx` | Laptop Wi-Fi **adapter** traffic in Mbit/s in each direction, including SSH overhead and unrelated applications. |
| `gpu`, `sm`, `vram`, `temp` | Median V100 utilization in percent and SM clock in MHz, peak VRAM use in MiB and peak temperature in °C. |
| `blit_ms` | Mean receiver draw time for the full session including startup. |
