# From Vulkan calls to a displayed frame

The [launcher](wifi.py) starts a single-use Linux process, gives it a fresh session value over standard input, and waits for the selected GPU name. A temporary Vulkan ICD manifest applies only to the client process. The Windows-game path uses a loopback SSH forward. For a Linux game the client and server talk locally, and a second SSH session launches the game under Xvfb.

The [Rust ICD](crates/icd/src/client.rs) translates supported Vulkan calls into [requests](crates/wire/src/types.rs). The authenticated protocol carries serialized requests and replies. The [Linux engine](crates/server/src/engine/vulkan.rs) owns real Vulkan resources, executes commands and handles readback. The server video output and receiver acknowledgements use separate directions of the original SSH session. Neither the application's process memory nor a Windows graphics driver is migrated between operating systems.

## Upload compression

Start in [CommandWriter](crates/wire/src/history/writer.rs) and [the matching reader](crates/wire/src/history.rs). Both objects belong to exactly one connection. Stock packets serialize a request with postcard. Above 1,024 bytes the ordinary writer tries independent Zstandard level 1 compression, keeping the plain bytes if compression does not help.

With `--history` the ICD selects requests before ordinary compression. A non-empty `WriteMemoryRanges` or `QueueSubmit.dirty_memory`, including direct children of `CommandBatch`, can use history. The size test covers the **entire serialized request**, from 4 KiB to 8 MiB inclusive. Other commands keep ordinary framing and leave the history unchanged.

One persistent Zstandard stream uses level −4, `windowLog=23` and `hashLog=17`. A block flush at each boundary makes the request decodable immediately without discarding history. Once the compressor has advanced, it must send that block even if it grew. Discarding a block would put the next request out of sync. The writer never reuses a GPU result or removes a draw call.

### VCZ3 layout

Integers are little-endian. The count excludes the first four bytes. The stream still uses the version 3 handshake. The launcher explicitly opts in on both endpoints. A stock reader cannot interpret history records.

| Offset | Bytes | Field |
| ---: | ---: | --- |
| 0 | 4 | `0xc0000000 OR (24 + compressed length)` |
| 4 | 4 | ASCII `VCZ3` |
| 8 | 4 | Sequence starting at 1, incremented only for history records |
| 12 | 4 | Optional compression time in microseconds, otherwise zero |
| 16 | 4 | Exact length of the uncompressed postcard bytes |
| 20 | 8 | XXH3-64 of those bytes with seed `(microseconds << 32) OR sequence` |
| 28 | variable | Next flushed segment of the same Zstandard stream |

The timing field excludes checksum and socket writes. XXH3 checks reconstruction. SSH authenticates the host and protects traffic. A corrupt block, sequence mismatch, unexpected end, size mismatch, trailing data or decoder error invalidates the session. A reconnect always creates fresh encoder and decoder state. The earlier VCZ1/VCZ2 relay formats have their own reader mode and cannot be mixed into VCZ3.

## Reducing waits and returning frames

A [server confirmation](crates/server/src/confirmed.rs) can include an already resolved reply and a small set of exact next-request byte strings. The [relay](command_stream.py) consumes the offer at most once. A different next request invalidates it and goes to the server. This avoids an extra exchange for a matching completion check without fabricating a result for a different fence.

The [display pipeline](crates/server/src/display.rs) allows two outstanding frames in this benchmark. Images leave in order as soon as possible. The [JPEG receiver](receiver/src/main.rs) or [video receiver](video/src/main.rs) decodes and displays each one and returns an acknowledgement. Inter-frame video compression and Vulkan upload compression are independent.

## Where to start changing code

- [CPU example](crates/wire/examples/history.rs) and [writer tests](crates/wire/src/history/writer/tests.rs) for sizes, recovery semantics and an all-changing control.
- [Client batch tests](crates/icd/src/client/batch_tests.rs) for command grouping and synchronization.
- [Linux game worker](arena_host.py), [Win32 viewer](viewer.py) and [comparison code](compare.py) for the timedemo path.
- [Measurement definitions](BENCHMARKS.md#csv-units) for interpreting a run.
