# Contributing

You can help with one computer, even if it has no discrete GPU. Start with the [CPU example](README.md#try-it-on-a-cpu). A slower result is just as useful as a faster one. You can also [suggest a workload](https://github.com/PRIKOL2021/vulkan-over-wifi/issues/new?template=workload.yml) before running tests.

## Share a measurement

1. Note the commit, OS, CPU architecture and the test path. Add the GPU model and driver version for GPU tests. A general description like Wi-Fi or Ethernet is enough.
2. Run the exact comparison in [BUILD.md](BUILD.md). Keep the same resolution, image quality, driver, location and power settings for the whole sequence. Keep the viewer open, including slow runs. Report interruptions separately. Avoid selecting only the fastest run.
3. [Open a test report](https://github.com/PRIKOL2021/vulkan-over-wifi/issues/new?template=report.yml), paste the three CPU rows or the Markdown table from `wifi.py compare`, and mention any visible artifacts. If it failed, include only the short redacted error and the last successful step.
4. Remove hostnames, usernames, addresses, local paths and any session information before posting. Never upload captures of GPU memory, game data, SSH settings, full logs or private keys.

## Propose a change

Fork this repository, create a branch, and open a pull request against `main`. Keep each change focused. Explain the problem, add a small regression test where possible, and report what you actually ran. Contributions are accepted under the project [MIT license](LICENSE). Retain the upstream notices and include the origin and license of any new third-party work.

Useful first tasks include testing different CPU architectures, verifying build instructions on another Linux distribution, and comparing compressibility of different synthetic upload patterns. For transport changes, report command sizes, throughput and slow intervals separately. Preserve the ordinary fallback and test the case where every byte changes.

## Checks by component

Run from the root of the checkout. The first group checks the launcher, tables and wire code without needing a GPU.

```sh
python -B -m unittest -q test_wifi
python -B results.py --check
cargo test --locked --release -p vkremote-wire --lib
cargo run --locked --release -p vkremote-wire --example history
```

For Linux changes with a functioning Vulkan host and the X11 development libraries, use the [local probe](BUILD.md#linux-build) and this suite.

```sh
xvfb-run -a -s '-screen 0 1280x720x24 -nolisten tcp' cargo test --locked --release --workspace --lib --tests --features vkremote-wire/frame-decode,vkremote-wire/frame-encode,vkremote-server/buffer-study --no-fail-fast -- --test-threads=1 --include-ignored
cargo test --locked --release --manifest-path receiver/Cargo.toml
cargo test --locked --release --manifest-path video/Cargo.toml
```

The latter two crates also contain Windows-specific code. Linux tests alone cannot establish that the receiver can display decoded video. Report compile-only checks separately from live tests. See [SECURITY.md](SECURITY.md) for private reporting and scope.
