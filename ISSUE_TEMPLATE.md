## Workload idea or measured result?

Use the [workload form](https://github.com/PRIKOL2021/vulkan-over-wifi/issues/new?template=workload.yml) for ideas or the [test report form](https://github.com/PRIKOL2021/vulkan-over-wifi/issues/new?template=report.yml) for results and compatibility problems.

For a [workload proposal](https://github.com/PRIKOL2021/vulkan-over-wifi/blob/main/USE_CASES.md), describe the application, graphics API, number of users, what changes between frames and how you would measure success. Mark it as untested and skip the test sections below if you have no measurements yet.

## What did you try?

- Commit and operating systems
- CPU and GPU models, graphics driver version if relevant
- Test path (CPU example, Vulkan probe, Linux game, Windows game, or build)
- Game and engine versions, codec, render profile, history setting
- Connection type (Wi-Fi, Ethernet or local)

## What happened?

Describe the expected and observed behavior, including the last successful step. For a build problem include the smallest relevant error message with identifiers removed.

## Measurements or steps to reproduce

Paste the three rows from the CPU example or the full Markdown table from `wifi.py compare`, including slower runs. Note any visible rendering issues, window problems or concurrent network traffic.

Please remove usernames, addresses, hostnames, paths and secrets. Keep SSH configuration, traces, game files and full logs private.
