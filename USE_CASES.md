# Where does a remote GPU help?

## A shared GPU for a design office

Imagine an architecture studio with several laptops and one GPU workstation. An artist submits a camera fly-through and goes back to editing. A colleague changes a material and needs one preview before a meeting. Both work from their desks. The workstation can give the preview the next free frame slot, then resume the animation.

**This is a proposed workflow.** The current code handles a single trusted rendering session. It has no job queue, per-user permissions, project storage or resource quotas. The [OpenArena measurements](BENCHMARKS.md) tell us about one session. They cannot tell us how many artists one GPU could serve.

| Task | What crosses the network | What the user cares about |
| --- | --- | --- |
| Final animation | A versioned scene and missing assets go to the server. Finished frames come back. | Time to completion, including upload and queue time. |
| Quick preview | Send a camera or material change against a known scene revision. Return one preview. | Time from request to first usable image. |
| Interactive viewport | A compatible local application sends Vulkan commands and uploads. The GPU returns a video stream. | Delay after an input, image quality and pauses while moving. |

### A first pilot with two people

1. **Start with one worker.** Use a non-confidential sample project. Measure a preview and an animation separately. Include the first upload, asset loading, peak GPU memory and output transfer.
2. **Submit both jobs.** Break the animation into short frame ranges. Let a preview run at the next boundary. Record preview wait time and the cost of reloading the scene. Limit priority requests so a long render still finishes.
3. **Repeat with one changed material.** Track bytes uploaded on a cold start and after the edit. The driver keeps a short byte history within one connection. A reusable, access-controlled asset store across jobs would be a separate feature.
4. **Compare with local rendering.** Can the artist get feedback sooner? How many final frames finish per hour? Try concurrent workers only after measuring how much memory both scenes need together. One card still has one memory budget.

For a Blender team, [Flamenco](https://flamenco.blender.org/about/) already schedules render jobs. Its [quickstart](https://flamenco.blender.org/usage/quickstart/) covers shared storage, a manager, workers and the Blender add-on. A Linux worker can run [Cycles with CUDA](https://docs.blender.org/manual/en/5.0/render/cycles/gpu_rendering.html) directly. This repository does not include a Blender integration or expose CUDA on Windows. The Vulkan experiment is relevant to the **interactive viewport** question, which needs its own application compatibility and latency tests.

Before sharing hardware across users, isolate processes, restrict project access, set memory and time limits, and handle cancellation and cleanup. Keep the raw Vulkan service private. Read the [security notes](SECURITY.md) before any trial.

## Other experiments

| Scenario | First experiment | What might rule it out? |
| --- | --- | --- |
| Laptop with integrated graphics | Run the [Linux timedemo with the Windows viewer](BUILD.md#openarena-on-linux-with-a-windows-viewer). Compare frame intervals and laptop CPU usage with local rendering at the same quality. | Decoding or network stalls can dominate. A 720p stream cannot establish native 4K display quality. |
| Vulkan compatibility lab | Start with the [device probe](BUILD.md#linux-build). Try a small, trusted sample on two hosts in turn. Compare the output and record the first unsupported call. | The driver implements a subset of Vulkan. Enumeration alone does not establish correct rendering. |
| Product configurator | As a future test, load a model once, rotate it, then replace its textures. Measure both upload volume and response to input. | Frequent GPU readbacks or large, constantly changing textures may erase the benefit. |
| Systems course | Run the [CPU example](README.md#try-it-on-a-cpu). Vary how many bytes change per upload and plot size against encoding time. | Compression adds work and may make fully changing data larger. This test measures no display latency. |

## Suggest a workload

[Suggest a use case](https://github.com/PRIKOL2021/vulkan-over-wifi/issues/new?template=workload.yml) with the application and rendering API, what stays on the client, what changes between frames, and the metric that matters to you. An untested idea is welcome.

If you [share a test result](https://github.com/PRIKOL2021/vulkan-over-wifi/issues/new?template=report.yml), include a local baseline and the slow runs. Share only anonymized numbers and public sample references. Keep private scenes, captures and credentials off GitHub.
