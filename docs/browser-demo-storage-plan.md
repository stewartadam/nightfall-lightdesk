# Browser demo storage unification plan

Dec 10, 2026 · @Stewart Adam · Revised Dec 23, 2026 · Draft for discussion

## Purpose and scope

Nightfall’s browser build is a demo and a way to review pull requests. It cannot output DMX. Live show operation, hardware support and production playback guarantees are out of scope.

Today a reviewer can open a PR preview and still be unable to test the change because the demo hides a menu, rejects a file operation or substitutes a built-in fixture catalog. Browser-only branches also let the preview diverge from desktop. The goal is for a reviewer to import a real GDTF, patch it, save the show, reload the preview and export a show that opens on desktop, using the ordinary Nightfall controls.

**A passing preview should exercise the code the PR changes.** Share commands, validation, lifecycle decisions, file formats and UI. Isolate differences in how each host picks, persists and serves files. A preview can verify what gets saved and exported. Only native tests can verify desktop directory replacement, permissions, watchers and filesystem recovery.

## Handoff · December 23, 2026

See the [matched release comparison](#matched-release-comparison--december-23-2026)
for the current playback and startup results. Earlier timings below describe
the experiments that led to this comparison.

Start on `codex/browser-storage-probes`. It branches from `codex/showfile-revision-storage` at `44607d47`, based on `develop` at `ef83996`. The storage commit can be reviewed independently. See `experiments/wasi-storage/README.md` for reproduction steps.

The original local commit `dfe038d` was lost before publication. The recovered branch combines the earlier storage snapshot with reconstructed media handling. The full native run below was repeated after recovery. The storage probe passed again under Wasmtime. The original full engine numbers are historical measurements.

| Evidence | Scope |
| --- | --- |
| Native suite | 3,921 passed, 13 skipped. Two Art-Net broadcast tests failed under sandbox network restrictions. Rerun with broadcast access. |
| New history probe | The original component passed under Wasmtime. Chromium passed with the P3 publication order described below. The synthetic cue save read 1,646 bytes and wrote 689 bytes. |
| Older full engine | The Chromium baseline copied 48 MiB during save. Its build still targets the old prototype. It cannot validate the new lifecycle. |

The [release probe](../experiments/wasi-storage/README.md#phase-2c-release-measurements) saved a changed cue without touching the 16 MiB track. Reusing the hash, gzip payload and directory handles reduced median OPFS save time from 5.65 s to 2.67 s on the same host. The in-memory control retained P3 and JSPI and took 2.02 s with these changes. Fresh workers reopened and exported the saved cue and media. The earlier debug build took 39.28 s for the OPFS save.

### Phase 3 host comparison

All nine [release runs](../experiments/wasi-storage/README.md#phase-3-release-measurements)
passed on Linux with Chromium 160.0.8195.19. Each host opened a converted show,
edited a cue, saved, reloaded in a fresh worker, uploaded a GDTF and exported a
ZIP. Every cue save read about 680 KB and wrote 2.03 MB without touching the
unchanged 16 MiB track. The tests verified publication order and the saved and
exported cue and media.

Median milliseconds across three runs per host, excluding module instantiation.
The memory driver lacks synchronous access handles.

| Host | Open | Cue edit | OPFS save | Memory save | Reload | ZIP export |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| P3 streams | 7,884 | 594 | 1,831 | 1,440 | 8,039 | 18,140 |
| P1 streams | 4,457 | 364 | 1,733 | 1,143 | 5,247 | 15,331 |
| P1 synchronous handles | 4,623 | 441 | 1,535 | — | 4,646 | 11,063 |

All three use JSPI to let Wasm suspend while JavaScript awaits a promise.
Both stream hosts use asynchronous Blob reads and OPFS writable streams.
P1 exposes buffer operations through `fd_read` and `fd_write`. P3 passes
streams through jco's generated component bindings and the adapter transfers
up to 64 KiB per chunk. P1 synchronous handles perform file reads, writes and
flushes directly in the worker. Directory lookups and handle acquisition
still use JSPI.

**What explains the gap?** With the same P1 binary, synchronous handles cut
median export time by 4.27 s and observed JSPI promises from 7,328 to 90.
That comparison changes the file API as well as suspension frequency. P3
streams took another 2.81 s over P1 streams despite observing only 1,417
promises. Even the cue edit, with zero payload I/O or observed JSPI promises,
was slower on P3. Promise counts alone cannot explain the difference.
Save ranges overlapped. Fixed run order, the reused Phase 2c P3 guest and
three samples per host limit attribution.

### Phase 3 parity results

The [follow-up probe](../experiments/wasi-storage/README.md#phase-3-parity-and-profiling)
kept both release binaries and added synchronous OPFS handles behind P3's
component streams. All eight unprofiled Chromium tests passed. Milliseconds
below show the first and second runs separately. Run one followed table
order and run two reversed it. Each warmed edit result is the median of ten
cue renumbers after four warm-ups. None of the 80 measured edits transferred
file bytes or produced an observed JSPI promise.

| Host | Open | Warm edit | Save | Reload | ZIP export |
| --- | ---: | ---: | ---: | ---: | ---: |
| P1 streams | 5,294 / 5,000 | 353 / 485 | 1,723 / 1,524 | 5,858 / 4,819 | 16,986 / 15,436 |
| P3 streams | 8,135 / 8,153 | 721 / 537 | 1,790 / 1,854 | 8,019 / 7,789 | 18,757 / 18,608 |
| P1 sync | 4,447 / 5,978 | 356 / 331 | 1,529 / 1,259 | 5,689 / 4,387 | 15,220 / 10,060 |
| P3 sync | 6,711 / 6,447 | 582 / 511 | 2,227 / 1,898 | 6,079 / 5,980 | 12,510 / 11,015 |

**Synchronous handles narrowed the gap on bulk I/O.** P3 export improved by
6.25–7.59 s and beat P1 sync once. P3 used 1,026 reads per export against
6,525 for P1. P3 sync retained 1,449 observed JSPI promises because the
component still exchanges streams. P1 sync had 90. P3 sync saves were slower
than P3 streams in both runs. Two samples per host cannot establish equivalence.

**Warmed edits still favor P1.** Two separate CPU profiling runs passed, one
per synchronous host. During the ten P3 edits, 34,587 of 35,665 leaf samples
were Wasm. Of those, 4,535 landed in jco's small context-slot module. Its
`get0` and `set0` exports supply the P3 core's stack-pointer imports in this
build. This accounts for about 13% of all P3 edit samples. Both hosts also
showed allocation and cue materialization work. These samples identify a
cost outside storage but cannot explain the whole gap or predict the benefit
of removing a call.

**Export has a separate cost.** P3's generated managed-buffer `write` and
queue `drainInto` routines accounted for 5,493 of 52,389 export samples.
Both have paths that push individual elements into arrays. The probe's own
typed-array conversion took only 106–143 ms per unprofiled P3 sync export.
Profile counts include idle and unattributed samples. They cannot be added
to elapsed waits. If pursuing P3 further, benchmark a toolchain that reduces
stack-pointer calls and uses bulk byte transfers against these same controls.
Keep P1 sync as the current baseline.

**Handle lifetime.** Both synchronous adapters request `read-only` handles
for reads. The first edit after fixture upload exposed conflicting exclusive
reader locks on P1. Writers retain exclusive access. P3 flushes and closes
its writer at stream EOF before the history sync barrier. Its reader releases
the shared lock on the final chunk, cancellation or failure. Check shared
read support on other browsers before relying on this behavior.

### Engine responsiveness

**Keep P1 with synchronous OPFS handles as the integration baseline.** On the
demo show, P1 had enough average throughput for 60 Hz cue playback but still
missed the 16.67 ms budget on 38% of cue frames. P3 missed it on 78%.
For Sparkles FX the corresponding shares were 0.3% and 20.6%. P1 also had
lower selection and programmer latency. Preserve a small application boundary
around boot, tick, output, commands and requests so a later P3 migration can
reuse the show layout, storage policy and worker protocol.

The [responsiveness probe](../experiments/wasi-storage/README.md#engine-responsiveness)
ran on Linux with two CPUs and Chromium 160.0.8195.19. All eight runs passed.
We reused the release P1 guest and rebuilt P3 with matching frame exports.
Both used JSPI and synchronous OPFS. The demo contains 56 fixtures and 2,646
elements. The large variant doubles the patch while leaving the active cue
and effect targets unchanged. Each case ran twice in opposite order.
The timed loops observed no file payload I/O or JSPI promises.

Pool the raw samples across both runs for each cell. Times are median / p95
milliseconds, with 320 frames per playback workload and 80 successful
commands per interaction. Frame time includes the engine tick and copying
publications to the worker. Command time includes dispatch through completion.

| Workload | Demo P1 | Demo P3 | Large P1 | Large P3 |
| --- | ---: | ---: | ---: | ---: |
| Idle | 4.3 / 8.4 | 7.0 / 13.2 | 5.6 / 10.5 | 11.2 / 17.9 |
| Cue fades | 15.1 / 25.4 | 19.7 / 39.2 | 18.2 / 27.6 | 25.8 / 41.3 |
| Sparkles FX | 7.3 / 10.9 | 12.7 / 22.6 | 12.2 / 19.8 | 17.3 / 24.0 |
| Select 40 elements | 5.4 / 8.5 | 9.0 / 12.3 | 6.8 / 11.1 | 12.9 / 17.9 |
| Adjust red level | 6.4 / 10.4 | 13.0 / 20.0 | 9.4 / 14.6 | 16.8 / 21.5 |

Before copying publications, demo cue ticks alone took 14.7 / 24.7 ms on P1
and 19.5 / 39.0 ms on P3. This places most of the difference inside the tick
call, including its bindings. The worker advanced simulated time by 1/60 s
without sleeping. Dividing frame count by summed frame time gives the
following throughput in ticks per second. These estimates exclude Go commands,
rendering, page messaging and scheduling. Neither host guarantees smooth
60 Hz playback on this machine.

| Worker throughput | Demo P1 | Demo P3 | Large P1 | Large P3 |
| --- | ---: | ---: | ---: | ---: |
| Idle | 213 | 123 | 166 | 86 |
| Cue fades | 60 | 44 | 54 | 36 |
| Sparkles FX | 132 | 69 | 74 | 55 |

Main Wasm responses were 60,834,267 bytes for P1 and 62,366,304 for P3.
Streaming compilation including overlapping localhost transfer took 1.09–2.27 s
on P1 and 0.97–1.66 s on P3. Total module loading through instantiation
took 1.11–2.31 s and 1.03–1.73 s respectively. Stored engine creation from
the seeded demo added 13.88–13.95 s on P1 and 10.18–10.47 s on P3. With only
two starts per size and host, these timings do not establish a startup winner.
Both guests retained about 140 MiB of linear memory capacity on the demo and
255 MiB on the larger patch from boot to completion. Live allocations, browser
memory and production network download times remain unmeasured.

### Comparison with the non-WASI demo

**Keep P1 as the WASI candidate, but investigate startup and large-show
playback before switching the demo.** Stored P1 took about 5 s longer to
open the demo and 5.8 s longer on the doubled patch. Its median cue frame
took about 15% longer on both sizes. Selection and programmer medians
stayed within 1 ms of the current demo. P3 opened the stored demo about
2 s faster than P1 but exceeded the cue budget much more often.

All 32 Chromium tests passed on two Linux CPUs. Compare within this run
because absolute times changed since the earlier measurements. Each host
ran once in each position per size. Pool 640 frames or 160 successful
commands per cell. Times are median / p95 milliseconds. Throughput counts
worker ticks per second, excluding UI rendering and page messaging.

| Show and host | Idle | Cue fades | Sparkles FX | Select 40 | Adjust red | Cue ticks/s | Cue >16.67 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Demo current | 2.8 / 5.9 | 10.6 / 19.5 | 5.8 / 9.2 | 4.6 / 8.5 | 6.1 / 10.0 | 85.3 | 8.6% |
| Demo P1 JSON | 3.1 / 6.7 | 12.1 / 18.6 | 5.9 / 8.8 | 4.7 / 8.3 | 5.2 / 8.0 | 79.5 | 10.8% |
| Demo P1 OPFS | 3.5 / 7.2 | 12.2 / 20.3 | 5.9 / 9.7 | 4.2 / 7.5 | 5.2 / 9.8 | 75.3 | 15.0% |
| Demo P3 OPFS | 5.2 / 8.1 | 16.1 / 24.6 | 9.2 / 14.2 | 7.2 / 10.5 | 10.3 / 14.6 | 57.8 | 45.9% |
| Large current | 4.4 / 9.1 | 13.0 / 19.0 | 7.5 / 11.4 | 6.2 / 10.8 | 8.2 / 15.2 | 74.0 | 12.8% |
| Large P1 JSON | 5.1 / 10.2 | 16.5 / 28.0 | 9.7 / 17.5 | 5.9 / 9.7 | 8.3 / 14.9 | 55.2 | 47.7% |
| Large P1 OPFS | 5.2 / 11.0 | 15.0 / 24.8 | 8.9 / 15.1 | 6.3 / 12.0 | 7.8 / 14.3 | 61.1 | 36.4% |
| Large P3 OPFS | 7.9 / 13.3 | 20.9 / 29.4 | 13.8 / 23.3 | 10.6 / 16.1 | 13.7 / 21.5 | 46.2 | 85.3% |

Median startup and linear memory capacity after open, demo / large.
Module load includes local transfer, compilation and instantiation.

| Host | Raw main Wasm (MB) | Load (s) | Open (s) | Capacity (MiB) |
| --- | ---: | ---: | ---: | ---: |
| Current | 28.1 | 0.36 / 0.45 | 5.23 / 5.77 | 100 / 173 |
| P1 JSON | 60.8 | 1.08 / 1.06 | 2.11 / 2.78 | 104 / 184 |
| P1 OPFS | 60.8 | 0.99 / 1.15 | 10.25 / 11.56 | 140 / 255 |
| P3 OPFS | 62.4 | 1.08 / 1.16 | 8.14 / 10.50 | 140 / 255 |

The current demo uses develop 3bbe1179 with wasm-bindgen and wasm-opt.
The revised probes adapt 6d45278f with Cargo release builds and different
bindings. Source, optimization and packaging differences prevent attributing
the gaps to the ABI alone. The server streams uncompressed Wasm. JSON
preparation and OPFS seeding precede timing, so these numbers exclude
production download and first-visit setup.

Both P1 modes use the same binary. Opening the seeded compressed show cost
8.1–8.8 s more than opening prepared JSON. Profile that entire path,
including decompression and validation, before blaming filesystem calls.
The warmed loops observed no payload I/O or JSPI promises. The cue gap
persisted with P1 storage disabled, so compare matched source and build
settings before optimizing the adapter for playback. Four runs leave
substantial variation, especially for large P1 JSON cue medians (15.3–19.4 ms).

The [P1 recovery experiment](#writer-recovery-and-media-io) covers interrupted
cue saves. Track replacement, quota errors and browser support remain open.
All three hosts used JSPI and OPFS. A bridge without JSPI and IndexedDB remain
untested in this comparison.

### Matched release comparison · December 23, 2026

**P1's earlier 15% cue penalty did not repeat. Opening a stored show still
copies the track into a draft.** Compared with non-WASI, stored P1 took
3.6% longer per median demo cue frame and 4.0% longer on the doubled patch.
P3 took 53% and 43% longer respectively. Keep P1 for experiments and pause
production integration for discussion. The first startup issue to address
is the draft copy. None of the hosts sustained 60 Hz cue playback here.

All 32 [rotation tests](../experiments/wasi-storage/README.md#engine-responsiveness)
passed in Chromium 160.0.8195.19 on Linux with a four-CPU quota and 16 GiB
of RAM. Each host occupied each position once per size. The large show
reversed each order. All three used develop `7c698d06`, Rust nightly
2026-12-08, Cargo release and Binaryen 130 `wasm-opt -O`. The WASI builds
overlay the prototype and revision lifecycle on that base. P1 JSON and
P1 OPFS use identical Wasm. Both OPFS hosts use synchronous file handles.
The bindings, target libraries and enabled engine features still differ.
The earlier runs also used a different machine. This comparison cannot
assign the change from 15% to any one build flag or source change.

Worker times in ms, pooled median / p95 of 640 frames or 160 commands.
Tick excludes publication drain. Late means over 16.67 ms including drain.
Rendering, page messaging and real-time pacing are outside the test.

| Show and host | Idle | Cue | FX | Select 40 | Adjust red | Cue tick median | Cue ticks/s | Late cues |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Demo non-WASI | 5.3 / 10.8 | 16.7 / 25.9 | 9.1 / 16.8 | 7.8 / 15.5 | 11.2 / 20.9 | 16.4 | 56.7 | 50.3% |
| Demo P1 JSON | 5.6 / 13.5 | 17.0 / 29.1 | 9.5 / 15.9 | 7.0 / 12.0 | 9.8 / 22.9 | 16.6 | 54.7 | 52.3% |
| Demo P1 OPFS | 5.6 / 14.7 | 17.3 / 32.3 | 9.2 / 17.2 | 6.6 / 13.0 | 9.9 / 18.1 | 16.9 | 52.7 | 54.2% |
| Demo P3 OPFS | 8.5 / 16.4 | 25.6 / 46.3 | 14.6 / 23.8 | 10.2 / 15.2 | 16.4 / 29.9 | 24.9 | 34.4 | 79.7% |
| Large non-WASI | 7.0 / 12.7 | 20.2 / 31.0 | 14.1 / 27.5 | 12.4 / 22.1 | 15.8 / 31.5 | 20.0 | 47.2 | 78.1% |
| Large P1 JSON | 8.0 / 17.4 | 22.1 / 40.8 | 15.2 / 26.8 | 10.9 / 19.6 | 13.8 / 21.2 | 21.7 | 40.7 | 83.9% |
| Large P1 OPFS | 7.6 / 15.8 | 21.0 / 30.7 | 15.7 / 27.7 | 11.0 / 31.3 | 14.2 / 28.4 | 20.7 | 45.9 | 83.3% |
| Large P3 OPFS | 13.6 / 27.5 | 28.8 / 50.5 | 22.3 / 41.0 | 16.7 / 24.3 | 21.8 / 38.3 | 28.2 | 33.9 | 87.2% |

The warmed loops observed no payload I/O or JSPI promises. Disabling
storage on P1 did not consistently improve playback. Per-run large cue
medians overlapped at 19.85–21.05 ms for non-WASI and 20.30–21.55 ms
for stored P1. Four runs cannot establish a small fixed penalty. P3's
27.75–29.65 ms range was separate. Median per-frame cue drain took
0.1 ms on non-WASI and P1 and 0.2 ms on P3. Most of the gap was already
present when the tick returned.

Four separate demo profiles covered the 160 cue frames plus three Go
commands. In P3, 1,900 of 27,138 leaf samples (7.0%) landed in jco's
context-slot Wasm module. Functions 4 and 5 at offsets 167 and 180 are
`get0` and `set0`, which supply the core's stack-pointer imports. This
matches the earlier edit profile and identifies work specific to P3.
The two P1 profiles shared the same five hottest Wasm functions. Sampling
perturbed playback substantially, so these counts cannot predict savings
or explain the full P3 gap. Only the unprofiled rotations contribute times.

Median startup and guest capacity, demo / large. Streaming compilation
overlaps local transfer and is included in load. Open starts after
instantiation. Prepared JSON and standalone OPFS fixture seeding precede
timing. Capacity stayed unchanged from open to the end of each run.
It measures allocated linear memory pages, excluding JS and browser memory,
and gives no measure of live allocations or peak process memory.

| Host | Raw main Wasm (MB) | Load (s) | Compile (s) | Open (s) | Capacity (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Non-WASI | 28.10 | 0.93 / 0.65 | 0.88 / 0.61 | 8.54 / 10.28 | 99.9 / 173.3 |
| P1 JSON | 37.89 | 1.42 / 1.32 | 1.39 / 1.27 | 7.13 / 8.57 | 111.5 / 184.7 |
| P1 OPFS | 37.89 | 1.51 / 1.35 | 1.48 / 1.30 | 23.26 / 26.28 | 111.0 / 193.8 |
| P3 OPFS | 38.07 | 2.31 / 1.69 | 2.23 / 1.59 | 18.82 / 21.05 | 110.4 / 171.7 |

Both WASI modules were about 35% larger. Their extra load time was small
compared with the stored open penalty. P1 stored open took 16.13 / 17.71 s
longer than P1 JSON. The stored path also builds the desktop fixture library
and establishes a clean baseline. P1 guest checkpoints below are independent
medians in ms. The JSON load interval parses the prepared text.

| P1 interval | JSON demo / large | OPFS demo / large |
| --- | ---: | ---: |
| Build app | 408 / 398 | 1,897 / 2,123 |
| Read and decompress | — | 104 / 141 |
| Parse and validate | 2,176 / 3,217 | 2,329 / 3,749 |
| Hash source | — | 263 / 245 |
| Resolve saved baseline | — | 34 / 35 |
| Prepare draft before serialization | — | 14,326 / 14,907 |
| Serialize | — | 255 / 220 |
| Compress and write | — | 407 / 364 |
| Sidecar through draft promotion and fixture setup | — | 144 / 113 |
| Apply snapshot | 117 / 147 | 273 / 279 |
| Refresh clean hash | — | 295 / 323 |
| Settle runtime and drain | 4,336 / 4,622 | 2,994 / 3,511 |

**The track copy explains most of P1's startup gap.** Each stored open
read all 16 MiB from the seeded track and wrote it into the working draft.
Eight additional tests passed with the same snapshot and a one-byte track,
two runs per stored host and size in opposite orders. P1 draft preparation
fell to 287 / 424 ms and total open to 9.48 / 12.22 s. P3 opened in
12.28 / 14.68 s, reversing its lead with the larger payload. These controls
ran after the main rotations and have fewer samples.

For the demo, P1 logged 2,085 reads and 2,088 writes versus 38 and 41
with one byte. The extra 2,047 calls each way fit an 8 KiB copy loop.
Median accumulated synchronous read and write times were 6.24 and 8.02 s
with the full track. JSPI promises held at 51 in both cases. P3 used
265 reads and 473 writes with the full track despite 611 promises.
Operation timers overlap stages. The copy happens on standalone open,
separate from the earlier cue saves that reused immutable media.

### Playback with the visualizer and concurrent edits

**The renderer saturated this machine.** Across nine [demo sessions](../experiments/wasi-storage/README.md#playback-in-the-browser-demo)
the worker visualizer submitted only 0.65–0.92 frames/s during cue playback
and 0.20–0.29 during edits. That leaves just three or four full renderer
intervals per editing phase. These measurements describe CPU contention
on this host. Repeat on a GPU before drawing conclusions about presentation
or treating the percentages as a general P1 cost.

Chromium 160 ran headless on four Linux CPUs without an exposed GPU,
with SwiftShader enabled, low beam quality and a 326 × 499 canvas in a
1100 × 720 viewport. All hosts used the same release UI from the probe
branch and the 56-fixture show. Engines used the matched release settings
above. The app P1 guest preserves startup publications and command IDs.
It uses JSPI for boot and synchronous exports for playback and edits.
Each host occupied each position once. The browser restarted after the
first two successful sessions. Only completed sessions are included.

Times are pooled median / p95 in milliseconds. Tick measures engine
execution. Go, selection and red measure command submission from the page
through successful response, excluding pointer input and paint. Each cell
for a command contains 36 samples. Page intervals measure animation callbacks.

| Host and workload | Tick | Go | Select 40 | Adjust red | Page interval |
| --- | ---: | ---: | ---: | ---: | ---: |
| Non-WASI cues | 80 / 129 | 313 / 443 | — | — | 20 / 83 |
| P1 JSON cues | 90 / 195 | 394 / 710 | — | — | 21 / 98 |
| P1 OPFS cues | 92 / 158 | 365 / 588 | — | — | 20 / 85 |
| Non-WASI with edits | 73 / 146 | 294 / 481 | 510 / 1,192 | 395 / 862 | 24 / 221 |
| P1 JSON with edits | 76 / 177 | 366 / 970 | 534 / 902 | 356 / 766 | 22 / 218 |
| P1 OPFS with edits | 74 / 148 | 307 / 972 | 484 / 702 | 389 / 659 | 22 / 201 |

Stored P1's median cue tick was 15% longer than non-WASI in this run.
Individual session medians overlapped (81–104 versus 71–84 ms). During
edits median ticks were within 1%, but p95 Go latency doubled on both P1
paths. Each command also triggers a tick. The editing phase always came
second and took 15–19 seconds versus 12–13 seconds for cues alone.
The workloads have different mixes of ticks and different time to warm up.

| Host | Gzip Wasm (MB) | Worker init (s) | Page to fixtures and clips (s) | End capacity (MiB) |
| --- | ---: | ---: | ---: | ---: |
| Non-WASI | 7.53 | 12.80 | 21.77 | 99.9 |
| P1 JSON | 10.52 | 13.42 | 22.49 | 133.8 |
| P1 OPFS | 10.52 | 30.94 | 40.44 | 129.1 |

Median worker init includes module loading and construction. Page timing
starts at navigation and includes worker init. OPFS seeding with the 16 MiB
track precedes navigation. Capacity measures guest linear memory only.
The worker keeps one instance alive throughout playback. Wasmtime's pooling
allocator targets repeated instance creation in Wasmtime. Chromium uses its
own WebAssembly runtime, so this setting cannot affect the measured path.

## Proposed direction

Use per-show revisions and immutable media in the shared Rust lifecycle. For the next browser integration, test a dedicated worker using WASI Preview 1, JSPI for asynchronous operations and synchronous OPFS file handles. Keep a single browser store. Reconsider the host boundary if the supported preview browsers, build tools or failure handling make this impractical.

Prefer the implementation that exercises more shared production behavior with fewer browser exceptions. Reject a repository design that requires a second implementation of save, import or fixture policy. Equally, avoid building a general-purpose transactional filesystem solely to preserve desktop system calls in a demo.

## What the prototype established

| PR | What it adds |
| --- | --- |
| [#677](https://github.com/stewartadam/nightfall-lightdesk/pull/677) | Engine built for `wasm32-wasip1`, OPFS folder `nightfall/` mounted as `/nightfall`, save, open, drafts and export, and a service worker that answers the showfile routes |
| [#715](https://github.com/stewartadam/nightfall-lightdesk/pull/715) | New Showfile, empty or from the demo show |
| [#716](https://github.com/stewartadam/nightfall-lightdesk/pull/716) | The desktop fixture library: GDTF and OFL upload, meshes and gobo images |

[#718](https://github.com/stewartadam/nightfall-lightdesk/pull/718) offers a summary and ZIP before erasing the entire store. Preserve that safeguard for bulk deletion. Resetting demo content has a narrower scope and needs a standalone download of the current show, including unsaved edits. Use these PRs as behavioral references and reuse applicable tests.

The following observations come from source review at that revision. Performance impact still needs measurement.

| Observation | Consequence for the rebuild |
| --- | --- |
| `webui/lib/demo-opfs-storage.ts:105–115, 302–353` truncates existing files, rewrites moved files and flushes every open handle. | Preserve the last committed bytes and track changes as they happen. A shorter timer cannot make replacement safe. |
| `webui/lib/engine-runtime-embedded.ts:104–105, 199–219, 239–253` skips ticks during flush and sends API responses before persistence finishes. | Separate engine completion from durable completion. Measure elapsed time between ticks, including skipped ticks. |
| `webui/lib/demo-opfs-storage.ts:158–176` opens every file serially. | Measure startup against accumulated backups and fixtures. Check which consumers actually need synchronous path access. |
| `crates/browser-runtime/src/api.rs:278–334` reads a whole resource before slicing a range. | Bound reads and transfers before enabling uploaded audio. |
| `webui/public/demo-api-service-worker.js:71–80` can select an unrelated client. A missing current-show resource can also fall back to the bundle. | Bind requests to the correct session and show. Missing user assets must stay missing. |

## What must be shared

| Workflow | Shared behavior under test | Host-specific work |
| --- | --- | --- |
| New, Save, Save As, reopen | Command handlers, snapshot serialization, manifest, revision checks, dirty state and draft policy | Read and commit a stored revision |
| Show import and export | Archive layout, validation, asset collection and path resolution | File selection, byte streams and download destination |
| GDTF and OFL | Parsing, validation, duplicate handling, catalog updates and patching | Enumerate and store fixture sources, watch desktop folders |
| Board images, meshes, gobos and audio | Resource identity, validation, missing-file behavior and export inclusion | Retrieve bytes, serve ranges and play browser audio |

Audit the existing `hasDiskStorage()`, `BuiltInOnly`, audio-drop guards and missing routes against this table. Remove each demo shortcut when the shared flow works. Retain capability checks for actual host limitations. A browser adapter should never need to decide which fixtures are valid or which assets belong in an export.

## What the storage experiments showed

Two independent sources of write amplification showed up. Measurements below count bytes handed to storage APIs. They do not measure physical disk writes.

| Experiment | Result | Implication |
| --- | --- | --- |
| Ordered Preview 3 shim | Creating 16 MiB generated about 2.47 GiB of writes. A one-byte change elsewhere wrote about 112 MiB. | Avoid flushing an in-memory filesystem tree. |
| Direct OPFS adapter | The isolated one-byte edit wrote one byte. A real engine run saved and reopened a changed cue, preserved audio, imported a GDTF and verified a ZIP. | Keep direct file operations as the browser baseline. |
| Previous Rust save lifecycle on the direct adapter | A 16 MiB track was copied into the replacement draft, staged save and backup. | Fix the shared lifecycle. Switching browser storage alone leaves 48 MiB of redundant writes. |

The shim also returned an empty read immediately after a completed Rust write. The native Wasmtime control passed. Wait for stream completion before reopening, close handles before rename and keep an explicit session across component calls. Recheck these behaviors when changing tool versions.

## Save preparation and directory handles

Prepare the working draft and normalize scene object paths before hashing.
Keep the snapshot immutable after that point. The canonical hash sorts JSON
object keys for dirty detection. The gzip payload preserves the serializer's
ordering. Reuse each separately. Only a successful publication supplies the
clean hash and metadata to the command handler.

`EncodedSnapshot` borrows the normalized snapshot for as long as its gzip
bytes are in use. Validate asset references against that source before staging
the revision. Write the same bytes to the working draft, immutable object and
discovery copy with their own metadata and publication steps. Single-use
autosaves and exports still stream directly to their temporary files.

The shared directory cache stores successful parent lookups by parent handle
and child name. It never caches file contents or missing entries. Clear it
after removal, after any rename attempt including a partial recursive move,
and when the host drains the command. This assumes a single sequential writer.
Another tab changing the directory tree during a command would violate that
assumption. Keep the write completion checks independent of directory reuse.

## Publishing a temporary file on WASI

The guest can request directory creation relative to an already open directory
using `.`. When normalization leaves no child name, return WASI `exist` for
that directory. Passing an absent name to the browser can create a directory
named `undefined`. The memory control rejected the same call.

The direct OPFS host consumes each WASI write stream until end of stream, then awaits
`FileSystemWritableFileStream.close()`. Rust can keep that stream open across writes.
Calling `sync_all()` on the active writer deadlocked in Chromium after the first
60 bytes of the history index. The host waited for the stream to end while Rust
waited for sync to return before dropping the writer. A pause between chunks gives
the adapter no reliable indication that the guest has finished writing.

Keep this compatibility rule in [the history publication helper](../crates/showfile-history/src/lib.rs).
It applies to assets, snapshots, revision manifests and the index.

1. Flush the temporary file. On native and other non-P3 targets, sync the writer before closing it.
2. Convert the file to a temporary path. This drops the writer while retaining cleanup on failure.
3. On `wasm32-wasip3`, reopen that path for writing without creating, truncating or writing any bytes. The [direct host](../experiments/wasi-storage/p3-direct.js) waits for the pending write on that path, including OPFS close. Call `sync_all()` on this fresh handle and drop it before rename.
4. Persist the temporary path only after success. Keep the host's wait for pending writes before rename. The probe assumes a single writer and sequential operations. A global drain can block on another open stream.

On `wasm32-wasip1`, Rust can call `sync_all()` on the original temporary file.
Each `fd_write` completes before the guest resumes. The [direct P1 probe](../experiments/wasi-storage/direct.js)
implements `fd_sync` by awaiting writable stream close or by flushing a worker's
synchronous access handle. The guest must finish writing before sync because
the stream variant consumes the writer. Then drop the descriptor to release
the access handle's exclusive lock before `path_rename`. The P1 probe supports
this sequential workload only. A descriptor that receives more writes after
sync would need to reopen its stream while preserving the position and bytes.

The prototype ZIP response opens the finished archive by path. In the P1
build, pass `file.into_temp_path()` to `std::fs::read` so the writer closes
before the second open and the temporary name survives through the read.
Keeping the original descriptor open caused Chromium to reject a second access
handle and prevented stream cleanup. Preserve this order when integrating the
probe into the browser runtime.

Draft and discovery writes outside the history publisher can omit explicit
sync. Close still has to complete before the move. P1 waits in `fd_close` and
P3 drains outstanding writes inside the rename operation. These order checks
test visibility to subsequent operations, without establishing crash durability.

The extra P3 open is a workaround for this guest and host combination. Recheck it
when changing the Rust target, jco or host. Never replace the wait with a timer or
acknowledge sync while the OPFS write is pending. A successful close and fresh-worker
read demonstrate visibility. The P1 interruption tests below do not establish
P3 recovery or power-loss durability.

The [Chromium regression test](../experiments/wasi-storage/history/check.spec.mjs)
checks OPFS close completion, sync completion and rename request in order for each
temporary path. With Chromium 160.0.8195.19, Rust nightly 2026-12-08, jco 1.44.0
and preview3-shim 0.15.1, three fresh workers measured these logical payload bytes.

| Synthetic history operation | Read | Written |
| --- | ---: | ---: |
| Seed with a 16 MiB track | 671 | 16,777,832 |
| Save a changed cue | 1,646 | 689 |
| Reopen and verify | 16,778,020 | 0 |

## Shared show storage

**Integration target · [#764 at ff6b0803](https://github.com/stewartadam/nightfall-lightdesk/pull/764).** Discover revisions by their folders. Each folder contains a snapshot and a manifest. The desktop writer checks both files and publishes by renaming a directory. OPFS only proved single-file moves. For the browser, install the verified snapshot in a fresh revision folder and move its manifest into place last. The shared reader already skips folders without a manifest. Test interruption between the moves, failed validation and recovery under the next writer. Never replace an existing revision.

Audit directory operations separately for draft installation, import, conversion, export and Trash. Preserve the previous copy until the replacement is recoverable. Test interrupted moves and name conflicts before enabling each command. Do not emulate an atomic directory rename by recursively copying and deleting files.

### Earlier probe layout

The following measurements and `history.json` design describe the probe revision. Recheck them against #764 before drawing conclusions about production storage.

A saved `.nightfall-show` directory travels with its retained history. Each show owns its files. Global deduplication would make moving and deleting shows depend on other shows.

- `history.json` records ordered revision IDs and the staged draft. Publish it after the referenced files are complete. A revision ID is the SHA-256 digest of the manifest bytes.
- `revisions/` stores immutable manifests. Each records the container version, showfile schema, application version, timestamp, sequence, compressed snapshot checksum and logical filenames mapped to asset IDs.
- `snapshots/` and `assets/` store immutable objects by digest. Replacing audio under the same filename produces a new ID. A cue edit reuses the prior audio ID.
- The root snapshot and discovery sidecar support existing discovery. The runtime keeps a separate editable draft directory for path-based consumers and undo. Cold opens resolve unchanged media through draft bindings to immutable objects. A local replacement takes precedence. Fixture and FX packages still need physical files for directory scanning.
- Saving a legacy show takes one old-style backup during conversion. Existing external backup folders stay separate. Copy those separately if their history needs to move too.

### Restore and retention

Load the selected revision through the normal Rust parser and migration chain. Validate checksums and references before changing the working draft. Only a later explicit save creates a new saved revision. Historical snapshots stay byte-for-byte intact.

If the engine cannot read an old schema, keep the revision available. The `recover` example in `nightfall-showfile-history` lists revision IDs and can extract the original compressed snapshot and media to a new standalone show directory. It requires no showfile deserializer. An unknown container version or an unreadable manifest must stop destructive cleanup.

Count retention in prior saves, with zero meaning unlimited. Trace the saved head, retained revisions, staged draft and pinned assets before deleting objects. Active undo files remain in the separate working directory. Internal revisions share one failure domain with their show. Export an independent copy for protection against deletion or loss of the whole directory.

### Validation before browser rollout

The native tests cover a schema 19 demo with both audio tracks, unsupported-schema recovery, a damaged manifest, retention, undo pins and replacement audio at the same path. The runtime test changes a cue label with a 16 MiB track and checks that the media object remains unchanged. One Linux run recorded 5,335 bytes written by the test thread across draft and save. This is a small synthetic show. Repeat with the full demo in a browser.

Measure the browser separately. Capture total reads, writes and time for open, cue edit, draft save, explicit save, restore, Save As and export. Reject a cue save that writes unchanged media. The normal save path now reuses unchanged media IDs. Verify that it avoids rereading the track in Chromium and that replacement under the same filename creates a new object.

Inject write failures before and after index replacement, including quota exhaustion and interrupted draft installation. Check that the last published head can be recovered and that discovery agrees with it. Verify one writer per show and avoid depending on recursive directory moves for OPFS publication.


## HTTP and media

Keep the existing `demo-engine/api/…` URLs so images, Three.js, browser audio and ordinary fetch calls keep using the same interfaces as desktop.

- Wait for service worker control and an engine handshake before dependent requests. Test first visit, hard reload, upgrade with an old tab open and unavailable service workers. Use a stable script URL and version the message protocol. Avoid taking over an incompatible live session.
- Route by verified client or explicit session. Reject ambiguous requests. Pin resource reads to the intended show revision across seeks and show switches.
- Share resource resolution and validation with desktop. Serve bounded OPFS file slices after authorization. Avoid whole-file buffers across the worker boundary, including uploads and ZIP downloads.
- Test full responses, partial responses, invalid ranges, cancellation and missing files. Only the template may resolve bundled assets. A saved show’s desktop export must include everything needed for playback.

Keep page-side timeline audio playback. Enable uploaded tracks once streaming and export pass. Support local GDTF and OFL uploads, fixture editing, meshes, gobos and board images. Track MVR and other missing routes explicitly. Gate unavailable features individually. Keep GDTF Share sign-in, hardware I/O, native FX modules, pairing and quit outside the demo.

## Proposed demo experience after the core flows work

- **First visit.** Open the published demo immediately. Treat its snapshot and assets as one read-only, versioned template. Editing creates a recoverable draft. The first Save asks for a name and creates an independent show.
- **Return visit.** Offer the last show and draft recovery through the shared startup flow. A new release updates the template. Keep older template assets while drafts depend on them. A saved show must remain usable after the old bundle disappears.
- **Reset demo.** Before replacing any content, offer Download showfile, Cancel and an explicit Reset demo confirmation, including in a temporary session. Download a portable snapshot of the current in-memory show with its assets even if the user has never saved it. Leave the dialog open after download. Cancellation or export failure leaves the session and drafts intact. Only after confirmation and successful template loading may the demo draft be discarded. Preserve named shows, their drafts and installed libraries.
- **Delete all local data.** Show counts and logical size, offer `nightfall-demo-files.zip`, and require a separate confirmation. Reconstruct the desktop directory layout, including drafts, fixtures and assets. Never include internal object IDs or database files. Hold the writer lock through deletion, report failures and make interrupted deletion resumable.
- **Storage unavailable.** Explain whether another tab owns storage, the browser lacks a capability, or opening stored data failed. Offer a temporary session explicitly. Keep export available wherever feasible. Never overwrite an unreadable store with a fresh demo or label temporary changes as saved.

Show “Saved in this browser” with an Export action. Request [persistent storage](https://developer.mozilla.org/en-US/docs/Web/API/StorageManager/persist) from the page after the first successful explicit save. Report the result separately from save success. Warn that clearing site data removes local work and browsers may evict it. Avoid promising a specific retention period. See [browser storage policies](https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria) and [WebKit’s policy](https://webkit.org/?p=14403).

## Proposed P1 + OPFS PR stack

Stack on `claude/showfile-revision-storage` while the folder reorganization
is under review. Retarget the first PR to `develop` after it merges.
Verify PRs 1 and 2 against that layout and port only missing pieces.
Keep the numbers below as review references.
Keep this probe branch as evidence.
Keep the benchmark overlays, P3 workaround, generated binaries and JSON
control out of the shipping build. Use #677, #715, #716 and #718 for behavior
and reusable tests. Preserve the refreshed demo fixtures and versioned
template URL from #758 and #759.

**First milestone — save a cue, close the tab, reopen and export it to
desktop on an opt-in PR preview.** Keep the current demo as the default
through PR 8. Use one preview switch for the entire runtime so a failed
open cannot silently redirect a save to a different store.

| PR | Base | Review scope | Evidence required to merge |
| --- | --- | --- | --- |
| 0 · Browser compatibility probes | Probe branch only | Parameterize the engine tests by browser. Exercise actual worker operations before running the full engine. | Record browser versions and the first failing operation per engine using the matrix below. |
| 1 · Revision store gaps | Showfile reorganization | Publish checked revisions on OPFS with the manifest last. Preserve native publication, retention and standalone recovery. | Corrupt or missing objects cannot trigger destructive cleanup. Interrupted publication preserves the saved head. Recovery works without decoding the show schema. |
| 2 · Shared lifecycle gaps | 1 | Verify save, draft, checkout, discovery, resource and export paths against the merged layout. Check hash and encoding reuse from `78efd5de` and `75d0dccd`. | Native conversion, restore, undo, Save As and export pass. A cue save reuses media. Replacing audio at the same path changes its ID. Test the current demo schema. |
| 3 · P1 engine worker | 2 | Add the release build and one long-lived worker with a narrow command, tick, output and request interface. Keep storage out of the playback loop. | Compare startup publications, command IDs and errors with the existing demo. Verify warmed playback has zero storage calls and suspensions. |
| 4 · OPFS adapter and writer ownership | 3 | Mount one root, acquire its Web Lock before opening files, scope directory caches to operations, close temporary writers before moving files and propagate failures. | Run the real Rust save and [recovery tests](#writer-recovery-and-media-io). Add quota failure, interrupted draft installation and immediate writer takeover. Verify no late move overwrites a subsequent save. |
| 5 · Session and resource routing | 4 | Bind the service worker to the requesting client and show revision. Serve authorized, bounded reads through existing URLs. | Test first load, hard reload, old and new tabs, missing assets, range requests, cancellation and show switches under a deployed preview base path. |
| 6 · Editable preview and interchange | 5 | Use shared show management for New (empty or sample), Open and its integrity checks, Save, Save As, revision restore, draft recovery, import, export and Trash. Include the Reset demo safeguard above. | Switch worlds without reconnecting, preserve the outgoing draft, resync the UI and verify both transfer directions. Test failed saves, busy storage, template updates and reset cancellation. |
| 7 · Fixture library | 6 | Use the desktop GDTF and OFL library. Refresh the catalog after upload without relying on a file watcher. Serve meshes and gobos through PR 5. | Upload, patch immediately, reopen and export. Check duplicate and invalid files against desktop behavior. |
| 8 · Uploaded media and scene objects | 7 | Connect Object Library GLB uploads, board images and timeline audio to the shared validation and storage paths. Serve model and audio requests through PR 5. | Place and render an uploaded model. Seek, replace and undo audio. Reopen and export both. Verify bounded reads and no full-track copy on a cue save. |
| 9 · Preview rollout | 8 | Make P1 + OPFS the default for supported preview browsers. Retire superseded demo code after parity. Surface unavailable storage explicitly. | Pass the browser, performance and deployed-preview checks below. Verify rollback by serving the prior build without modifying stored shows. |

**Check the merged format before integration.** Verify backup and recovery
from failed conversion on a copy of a real show. Opening a show alone must
leave its saved files untouched. Keep folder changes in the separate PR.

PR 0 can proceed alongside the shared Rust changes. Resolve missing browser
capabilities before committing to the host in PR 3. PRs 7 and 8 can both
target PR 6 if reviewed independently. Only bulk download, storage usage
and deletion can follow rollout. Block PR 9 on desktop parity for show
management, fixtures, scene objects and timeline audio, and on the reset
checks below. A working OPFS adapter alone establishes none of these flows.

### Browser and performance checks

**Local capability results · December 23, 2026.** Playwright 1.66.0 on
macOS 27.2.1 (arm64), starting at `4f24b4d5`. Playwright installed its
mac15-arm64 fallback build for WebKit 27.2 (revision 2405). These are
Playwright results only. Shipping Safari still needs a deployed preview test.

| Dedicated worker operation | Chromium 160.0.8195.19 | Firefox 162.0 | WebKit default | WebKit persistent |
| --- | --- | --- | --- | --- |
| Suspend Wasm and resume with 42 via JSPI | Pass | Pass | Pass | Pass |
| Open OPFS root with `getDirectory()` | Pass | Pass | `UnknownError` | Pass |
| Open sync writer, write, flush and close | Pass | Pass | Blocked at root | Pass |
| Read back 42 through the first sync reader | Pass | Pass | Blocked at root | Pass |
| Open a second read-only handle while the first stays open | Pass | `NoModificationAllowedError` | Blocked at root | `InvalidStateError` |
| Move over an existing file and verify its contents | Pass | Pass | Blocked at root | Pass |
| Acquire a Web Lock and exclude another tab | Pass | Pass | Pass | Pass |
| Transfer the lock after worker termination | Pass | Pass | Pass | Pass |

Changing only the browser context to a fresh temporary persistent profile
(`WASI_PERSISTENT=1`) let WebKit reach the file operations. The default
profile's three storage errors all arose before opening a file. Only
Chromium passed the strict probe. Exercise overlapping reads on both
Firefox and WebKit before PR 5 assumes independent physical handles.

**Playwright WebKit writer recovery.** All four tests passed with
`WASI_BROWSER=webkit WASI_PERSISTENT=1` and the matched P1 release
on `7c698d06` (P3 built first, Binaryen 130). Termination before promotion
preserved cue 1.1 and retry saved 1.5. Termination requested at dispatch
and tab close after promotion both reopened cue 1.5. The new owner read
the complete replacement in 100 of 100 synthetic races. Dispatch may
precede termination by enough time for the move to finish. The
[media counts](#writer-recovery-and-media-io) matched Chromium and Firefox,
including zero media bytes read or written on the cue-only save.

**Playwright Firefox 162.0 on Linux.** The worker resumed a suspending
Wasm call, wrote and flushed a synchronous handle, read it back, replaced
an existing OPFS file and transferred a Web Lock across tabs. A second
simultaneous read-only handle on the same file failed with
`NoModificationAllowedError`. The strict capability test therefore fails.
Test overlapping resource requests before relying on concurrent reads in
PR 5. If needed, share one physical reader with independent offsets and
close it after the last logical descriptor releases it.

All four Firefox recovery tests passed using the existing matched P1
release. Termination before promotion preserved the old cue and retry
succeeded. Termination at dispatch and tab close after promotion both
reopened the new cue. All 100 synthetic takeover reads saw the complete
replacement. The [media byte counts](#writer-recovery-and-media-io)
matched Chromium. These tests did not measure playback speed.

- Run the [worker capability test](../experiments/wasi-storage/README.md#browser-capabilities)
  in Chromium, Firefox and WebKit through the repository Playwright wrapper
  with the embedded-demo target. Select the engine with `WASI_BROWSER`.
  CDP profiling requires Chromium. Check shipping Safari separately on the
  deployed preview. Record unsupported operations separately from test failures.
- In a dedicated worker, execute a suspending Wasm call, open concurrent
  read-only sync handles, flush and close a writer, replace an existing OPFS
  file, and transfer a Web Lock between tabs. An exposed method alone does
  not establish the required semantics. Run recovery and matched playback
  on each engine that passes. If a required browser fails, revisit the
  failing operation before adding a second backend or changing support.
- Repeat the [matched comparison](#matched-release-comparison--december-23-2026)
  on the integration revision with four balanced rotations. Separate template
  import from saved-show reopen. Report media bytes, time to usable UI,
  compressed size, memory, cue ticks and p95 Go latency with concurrent edits.
  Compare within each browser on the same machine. Investigate the measured
  startup and command latency gaps before switching defaults. Record the
  accepted tradeoffs in PR 9.

### Acceptance scenarios

Run common Playwright scenarios through the repository wrapper on native and embedded-demo targets. Keep assertions shared. Limit target-specific setup to host interactions such as file pickers and downloads. Verify the primary flow manually on an actual PR preview as well.

| Scenario | Expected evidence |
| --- | --- |
| Create empty and sample shows, edit, switch, recover and reopen | The active name, patch and cues follow the selected show without a page reload. Failed switches preserve the outgoing session. |
| Reset after editing the demo without saving | Cancel and simulate export failure. Both preserve edits. Download, open on desktop and verify unsaved cues and assets. Confirm separately and check only demo content resets. Repeat without persistent storage. |
| Upload local GDTF and OFL profiles, patch and reload | Both appear immediately in the patch wizard and survive reload. Available meshes and gobos render. Invalid uploads leave the catalog intact. |
| Upload a GLB in Object Library, place it, save and reopen | The model renders at the saved transform after reload and desktop transfer. A different show cannot accidentally resolve its model by filename. |
| Open a damaged latest save and restore a prior revision | Show the same warning and recovery choices as desktop. Preserve the original until an explicit save. |
| Move a show to Trash, restore it with a name conflict and empty Trash | Match desktop naming and confirmation. Keep unrelated shows and their drafts intact. |
| Edit a cue, save, reload and reopen | The saved change survives. A failed save reports failure and leaves the previous revision usable. |
| Save As, then edit the copy | The original remains unchanged. A cue-only save avoids unnecessary media duplication. |
| Export from preview and open on desktop, then reverse direction | Compare cue values, patch, fixture references and required assets. No bundled fallback masks missing files. |
| Drop timeline audio, seek, replace, undo, save and export | Playback follows the selected track across reload and desktop transfer. Invalid audio leaves the old track usable. Stop playback at the end. |
| Upload a board image, save and export | The correct image survives a show switch and opens on desktop. |
| Open a fresh preview or hard reload | File routes work under the deployed base path without a second reload. A second tab cannot answer for the first. |

Use an isolated browser profile or fresh origin for the transfer test. PR previews may have different origins. Cross-preview persistence is not a requirement.

## Writer recovery and media I/O

### Folder-based revision publication

The [WASI adapter in #786](https://github.com/stewartadam/nightfall-lightdesk/pull/786)
uses the revision folders from #764. Chromium and Firefox passed the same
12 Rust history tests on real OPFS through the worker's Preview 1 imports.
The session tests separately exercised two-tab writer exclusion, worker
termination, cross-folder moves and overlapping reads with independent offsets.

The recovery test seeded a synthetic snapshot and a 1 MiB track. A second
worker attempted to publish a new revision. Each row started with a fresh
storage root.

| Fault at the final manifest move | What the next Rust writer found |
| --- | --- |
| Inject a quota error before dispatch | Rust reported storage full. The original revision remained current and the incomplete folder was skipped. |
| Terminate before dispatch | The original revision remained current and the incomplete folder was skipped. |
| Request termination immediately after dispatch | Four runs per browser each reopened a complete revision, either the original or its successor. A fresh worker verified the subsequent edit. |
| Terminate after the move resolves, before Rust receives success | Both revisions were listed. The second was current despite the lost acknowledgment. |

In all cases the next writer published another metadata edit with opens
under `assets/` forbidden. A fresh worker then checked the new snapshot and
the original track checksum. On an uncertain outcome, reopen the history
before deciding whether to retry.

These tests exercise the shared history crate. They do not measure end-to-end
show loading or playback. The browser can finish the move before worker
termination takes effect, so the dispatch test cannot exclude a delayed
move in every case. Real device quota exhaustion, draft installation, power
loss and WebKit remain unverified for the folder layout.

### Earlier index-based experiment

The [Chromium experiment](../experiments/wasi-storage/README.md#writer-recovery)
uses the matched P1 release on `7c698d06`, JSPI and OPFS synchronous handles.
Rust skips its native file lock on Wasm. The experiment acquires an exclusive
Web Lock keyed by the storage root before the worker touches OPFS. This
protects cooperating tabs sharing the same origin and storage partition.
Every writer, including import and deletion, must use the same lock.

A cue save replaces `history.json` twice. The first move records a draft
while retaining the previous saved head. The second promotes the draft.
The top-level discovery snapshot is refreshed later. Recovery must follow
the index even if that cache is stale.

| Interruption at promotion | Result on reopening in the other tab |
| --- | --- |
| Terminate the worker before calling `move()` | The staged index retained cue 1.1. A retry saved cue 1.5 and another worker reopened it. |
| Request termination immediately after dispatch | The complete promoted index selected cue 1.5. The move may have finished before termination. |
| Close the tab after `move()` resolves, before Rust resumes | The promoted index selected cue 1.5. |

In both paused cases the other tab's edit failed before engine startup.
After ownership passed, the test compared the complete index text, checked
the selected immutable snapshot and every byte of the large track, and
queried the cue through a fresh Rust engine.

In a separate stress run, the next lock holder read the complete previous
index 78 times and the complete replacement 22 times across 100 worker
terminations immediately after dispatch. No read returned a missing, partial
or mixed file. This used synthetic JSON of alternating lengths. Treat a
lost save acknowledgment as an unknown outcome and reread the index before
retrying. The stress test sampled the first read under the new lock and
did not rule out a delayed move after that read.

The fixture contains a 16 MiB track and a one-byte track. Counts are logical
payload bytes at the adapter, excluding setup and independent verification.

| Operation | Media read (bytes) | Media written (bytes) |
| --- | ---: | ---: |
| Open standalone demo | 16,777,217 | 16,777,217 |
| First save converting it to revision storage | 50,331,651 | 33,554,434 |
| Open saved revision in a fresh worker | 16,777,217 | 0 |
| Renumber cue and save unchanged media | 0 | 0 |

Prioritize the standalone import and the full media read on reopen. A
cue-only save already reuses the media. The [cross-browser runs](#browser-and-performance-checks)
also exercised single-file promotion in Firefox and persistent WebKit.
They do not establish power-loss durability, atomic directory moves,
quota failure handling or recovery in shipping Safari.
