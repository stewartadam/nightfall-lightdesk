# 6. jemalloc as the global allocator on macOS and Linux

- Status: Accepted
- Date: 2026-12-07

## Context

Rust programs use the platform's allocator unless a crate sets `#[global_allocator]`: glibc malloc on Linux, libmalloc on macOS and the Windows heap on Windows. Profiles of the heavy scenario on Linux put `malloc` and `free` at about 8% of the engine thread's self time.

Services built on Tokio often switch to jemalloc or mimalloc because glibc slows down when one thread allocates memory and another frees it. Work stealing and handoffs to worker pools make that common in such services. Nightfall has little of that traffic, because the frame runs on one thread ([ADR 2](0002-single-threaded-ecs-executor.md)). Its cross-thread frees are limited to messages that the engine builds and Tokio workers send, and to step FX batches rendered by `orx-parallel`. The question was whether a different allocator helps anyway, through cheaper allocation on the engine thread.

Three builds of `nightfall-headless` from the same commit were compared: the system allocator, mimalloc 0.1.52 and `tikv-jemallocator` 0.7.0. Each ran the sample show with one passive websocket client in two scenarios:

- Idle: nothing playing.
- Heavy: 15 clips, 2 timelines and 34 step FX across 17 groups.

The builds ran interleaved for 6 rounds, with the start order rotated each round and 12 seconds of sampling per run. The tables show medians of the 6 rounds:

- Engine thread: CPU time per frame on the busiest thread, which runs the Bevy schedules.
- Process: CPU time per frame across all threads.
- Rounds faster: in how many of the 6 rounds the build used less CPU than the system allocator from the same round, for the engine thread and then the process.
- RSS: resident memory at the end of the run.

### Linux, 4 vCPU cloud container, glibc

| Scenario | Allocator | Engine thread ms/frame | Process ms/frame | Rounds faster | RSS |
| --- | --- | --- | --- | --- | --- |
| Heavy | glibc | 8.56 | 12.10 | Baseline | 153 MiB |
| Heavy | mimalloc | 8.09 (-5%) | 11.41 (-6%) | 5/6, 5/6 | 203 MiB |
| Heavy | jemalloc | 8.12 (-5%) | 11.33 (-6%) | 4/6, 4/6 | 142 MiB |
| Idle | glibc | 2.37 | 2.46 | Baseline | 128 MiB |
| Idle | mimalloc | 2.23 (-6%) | 2.31 (-6%) | 4/6, 4/6 | 156 MiB |
| Idle | jemalloc | 2.27 (-4%) | 2.35 (-4%) | 5/6, 5/6 | 102 MiB |

### macOS, Apple M5 Max, libmalloc

CPU came from `ps`, which has a 10 ms resolution, so differences under about 0.2 ms per frame are noise.

| Scenario | Allocator | Engine thread ms/frame | Process ms/frame | Rounds faster | RSS |
| --- | --- | --- | --- | --- | --- |
| Heavy | libmalloc | 3.50 | 13.72 | Baseline | 214 MiB |
| Heavy | mimalloc | 3.57 (+2%) | 12.18 (-11%) | 3/6, 5/6 | 404 MiB |
| Heavy | jemalloc | 3.63 (+4%) | 12.87 (-6%) | 1/6, 5/6 | 203 MiB |
| Idle | libmalloc | 2.18 | 2.24 | Baseline | 148 MiB |
| Idle | mimalloc | 2.23 (+2%) | 2.27 (+1%) | 3/6, 3/6 | 145 MiB |
| Idle | jemalloc | 2.27 (+4%) | 2.34 (+4%) | 2/6, 2/6 | 97 MiB |

The results show three things:

- On Linux, both replacements save about 5% of CPU, on the engine thread and across the process. The container's own noise is about ±15% per run, so the gain is small but consistent across rounds.
- On macOS, neither replacement makes the engine thread faster. Both lower whole-process CPU under heavy load, so the saving comes from the other threads.
- mimalloc roughly doubles resident memory on macOS under heavy load. jemalloc holds the least memory on both platforms, about a third less than libmalloc at idle.

## Decision

Set `tikv_jemallocator::Jemalloc` as the global allocator in `app-runtime`, so the desktop app and `nightfall-headless` both use it. Enable it on every target except Windows and `wasm32`:

- `tikv-jemallocator` doesn't support MSVC, so Windows keeps its system heap.
- The browser demo runs on `wasm32` and keeps the allocator that Rust provides there.

## Consequences

- macOS and Linux builds use slightly less CPU and less memory. The change doesn't remove any frame time on macOS, so it is no substitute for allocating less in hot paths.
- Windows builds behave differently from the others and have not been measured. Measure the Windows heap against mimalloc before changing its allocator.
- Every clean native build compiles jemalloc's C sources through `tikv-jemalloc-sys`, which adds a little build time.
- Memory profilers that hook the system `malloc` see no allocations from Rust code on macOS and Linux. Use jemalloc's own profiling or a Rust-level profiler instead.
- Revisit this decision if `tikv-jemallocator` stops being maintained, if it gains MSVC support, or if the allocation profile changes enough that the comparison needs repeating.
