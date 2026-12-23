# Browser WASI storage experiment

## Cloud handoff

Read [the storage plan](../../docs/browser-demo-storage-plan.md) first. Start from the repository root on `codex/browser-storage-probes`. Follow the Nightfall setup in CONTRIBUTING.md, including Playwright browser installation. Use the pinned nightly with the P3 standard library.

```sh
rustup target add wasm32-wasip3
npm --prefix experiments/wasi-storage ci --ignore-scripts
sh experiments/wasi-storage/build-history.sh
pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/history/config.mjs
```

The history test uses three fresh workers on a single temporary OPFS directory. Worker 1 imports 16 MiB and saves the first snapshot. Worker 2 saves a changed cue using the existing asset ID. Worker 3 checks the snapshot and verifies the stored object. Expect at least 16 MiB written on seed and read on verification. The middle worker should read and write under 100,000 bytes each. This threshold catches whole-track copies. The full engine must also show zero unchanged media writes by path.

This is a storage microbenchmark with synthetic snapshot bytes. The full engine
probe below also needs the older prototype. Fetch its source first in a shallow
checkout with `git fetch origin claude/demo-reset-download` and verify that
`git rev-parse --verify 6d45278f^{commit}` succeeds.

## Browser capabilities

Run this from a configured checkout. The probe serves its own worker and
tiny inline Wasm module. No experimental Rust builds are required. The
wrapper's preview mode expects an existing frontend build.

```sh
WASI_RECOVERY=1 WASI_BROWSER=firefox pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/engine.config.mjs --grep 'P1 capabilities'
```

Use `WASI_BROWSER=webkit` on macOS. Install the matching Playwright build
with `node scripts/run-playwright.mjs install webkit` if needed. Run browser
launches outside the macOS sandbox with approval. Use `WASI_BROWSER=chromium`
as the control. The experiment config reads this variable because the
wrapper's `--browser` option only accepts Chromium and Firefox. Leave
`WASI_PROFILE` unset outside Chromium.

Compare WebKit's default context with a fresh persistent profile by adding
`WASI_PERSISTENT=1` to the capability command. The latter launches a new
temporary browser profile per test and closes it afterward. Use the same
setting with `WASI_BROWSER=webkit` for writer recovery on macOS. The default
context failed at `navigator.storage.getDirectory()` on WebKit 27.2.

Capture the version, per-operation results and cross-tab lock result.
The strict capability assertion fails if any operation fails, including a
second simultaneous reader. A failure there alone still warrants running
the engine tests below. Use the same browser variable for those runs.
Playwright WebKit and shipping Safari require separate results.

## Writer recovery

Build the matched revised release guests as described below. The recovery
tests use only the P1 guest, synchronous OPFS handles and JSPI. From the
repository root run

```sh
WASI_RECOVERY=1 pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/engine.config.mjs --grep 'writer recovery'
```

Each test uses a fresh origin and storage root shared by two tabs. A Web
Lock guards the root from before boot through the last operation. The
engine tests let the draft move finish, then interrupt promotion of the
saved revision. The dispatch case requests termination on receipt of the
worker message. Chromium may already have completed the move by then.
The other tab checks the exact index, the immutable snapshot, the 16 MiB
track and the cue returned by a fresh engine. A separate stress test races
100 moves of alternating short and long JSON files against worker teardown
without loading Wasm.

The wrapper prints logical media bytes read and written in that order.
The `recovery` attachment includes per-path counters for completed steps and
the interrupted save. Fixture setup and independent verification bypass
the counters. See the [results](../../docs/browser-demo-storage-plan.md#writer-recovery-and-media-io).

## Revised full-engine probe

Run from the repository root after the history setup above. The build needs the
prototype commit, the parent of `44607d47` and the demo snapshot in Git LFS.

```sh
rustup target add --toolchain nightly-2026-12-08 wasm32-wasip1 wasm32-wasip3
(cd experiments/wasi-storage && sh build-engine.sh --release --revised && sh build-engine.sh --release --revised --p1)
pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/engine.config.mjs --grep comparison --repeat-each=3
```

Omit `--release` for an unoptimized build. The build adapts the current
checkout's lifecycle changes since the parent of `44607d47` to the prototype's
separate storage crate. It preserves the prototype's WASI staging names and
public entry points. Rebuild after changes. Both modes write to the same
ignored output directory. Build P3 first and use the same profile for both.
For the Phase 2c directory cache experiment, build only P3 and use
`--grep "p3 cue saves"` in place of `--grep comparison`.

The first worker converts a standalone show to revision storage. It seeds the
same 16 MiB synthetic track as the baseline plus a one-byte placeholder for the
second track required by snapshot validation. Playwright adds `?memory` to run
an edit against an in-memory copy of that tree before a separate worker edits
the original OPFS tree. Both workers open the show, renumber and save the cue.
The saved head must advance while retaining the track ID.
The save must issue no payload reads or writes
under `assets/` or `timeline-audio/`. The last worker checks the cue, media
bytes, uploaded fixture and exported ZIP.

The Playwright attachment `engine-io` records elapsed milliseconds including
pending writes and logical bytes by guest path. Temporary writes appear under
their original names. Direct fixture setup and independent verification reads
fall outside guest counters. These measurements exclude browser-internal copies.

The memory control keeps each engine's JSPI imports and stream adapter.
It uses the memory driver from `native-file-system-adapter` and emulates file
move with a Blob write and unlink. The fixture copy is outside the timer.
Only the OPFS run tests persistence across workers.

The comparison runs three cached hosts on separate fresh fixtures per repetition.
`host=p3` uses jco and the WIT session. `host=p1` uses the prototype buffer
exports with Blob reads and writable streams. `host=p1-sync` uses the same P1
binary with worker-only synchronous OPFS access handles. This last variant skips
the memory control because the memory driver has no such handles. Directory
operations still use JSPI. Each command waits for its matching successful
result in `command.rs`. All hosts exclude instantiation from the open timer.

The additional P3 control disables `?cache`. `directoryHandle` counts parent lookups sent to the
backend and `directoryHit` counts reused parents. The history probe checks
invalidation separately in a scratch directory outside the guest trace.

Read `stages` in order. Each entry measures wall time until the next marker in
the disposable Rust build. `encode snapshot` covers serialization and gzip
once per save. The draft and discovery copy each have a payload write and
sidecar interval. Staging the immutable revision includes asset validation
and storage. `drainMs` measures remaining host
work after the command returns. `calls` counts selected adapter operations
(including internal opens) and JSPI imports. `waits` sums milliseconds per
operation. JSPI promise lifetimes include host work and can overlap other waits.
They do not isolate the cost of suspension. Never add these values to stage times.

### Engine responsiveness

For the matched comparison, fetch develop commit `7c698d06` and the prototype
above. Use Git with `merge-tree --write-tree -Xtheirs` support. Put Binaryen
130's native `wasm-opt` on PATH for **all three** builds. In a separate
configured worktree at `7c698d06`, run `pnpm run wasm:demo` and check that
wasm-pack uses that executable. From this checkout run

```sh
(
  cd experiments/wasi-storage || exit 1
  export WASI_MATCHED=1
  sh build-engine.sh --release --revised &&
    sh build-engine.sh --release --revised --p1
)
```

This overlays the prototype and revision lifecycle on the pinned develop
tree and applies `wasm-opt -O` to P1 and the main P3 core after transpilation.
Use the separate worktree's package for `WASI_BASELINE` in the rotation below.
The summary includes median P1 open intervals in execution order and the
distribution of each frame's total time minus its tick time (`drain`).
Open intervals include synchronous work and waits until the next marker.
The final marker includes discarding startup publications. Input copying
before the first marker and host work after the last fall outside the stages.

Build both revised release guests as above. The P3 guest needs the `tick`,
`drain` and `pages` exports. P1 uses the prototype's existing exports.
Run without competing builds. Capture both wrapper logs or save each run's
`engine-io` attachments before starting the next run.

```sh
WASI_RUNTIME=1 pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/engine.config.mjs
WASI_RUNTIME=1 WASI_REVERSE=1 pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/engine.config.mjs
```

To include the non-WASI demo, build `pnpm run wasm:demo` in a separate,
configured checkout of develop (3bbe1179 for the recorded comparison).
Point `WASI_BASELINE` at its release package. From this repository root,
rotate the four hosts so each occupies each position once per show size.
The large show runs in reverse host order within each pass.

```sh
set -eo pipefail
export WASI_BASELINE=/path/to/develop/webui/assets/browser-runtime
for n in 0 1 2 3; do
  WASI_RUNTIME=1 WASI_ROTATION=$n pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/engine.config.mjs | tee experiments/wasi-storage/out/current-$n.log
done
node experiments/wasi-storage/summarize-runtime.mjs experiments/wasi-storage/out/current-*.log
```

For the separate media copy control, keep `WASI_BASELINE` set. Replace the
16 MiB payload with one byte and run the stored hosts in both orders. The
test verifies the track bytes read and written on open. Keep these logs
separate from the main rotations.

```sh
for n in 0 3; do
  WASI_RUNTIME=1 WASI_SMALL_TRACK=1 WASI_ROTATION=$n pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/engine.config.mjs --grep 'runtime p[13]-sync' | tee experiments/wasi-storage/out/small-$n.log
done
node experiments/wasi-storage/summarize-runtime.mjs experiments/wasi-storage/out/small-*.log
```

Check for eight groups with four runs each in the main comparison and four
groups with two runs each in the media control. The summary pools samples for
median and nearest-rank p95, retains each run's median and reports the
median of each startup and capacity metric. The server decompresses the
demo Wasm before the test so all main modules stream uncompressed.
`bindgen` calls the generated BrowserEngine API directly. `p1-json` uses the
same P1 binary as `p1-sync` with storage disabled. Both in-memory cases
receive prepared JSON. Only stored hosts open a seeded OPFS show.

To profile cue playback, keep `WASI_BASELINE` set and use a separate run.
The profile interval includes three Go commands between the measured
frames. The frame timings exclude those commands. Check the `helpers`
entries against the generated context-slot module in `out/engine/engine.js`.

```sh
WASI_RUNTIME=1 WASI_PROFILE=1 pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/engine.config.mjs --grep 'runtime .* demo'
node experiments/wasi-storage/summarize-profile.mjs experiments/wasi-storage/test-results/*/worker-profile.json
```

Each test uses a fresh worker and OPFS root. The large show duplicates all
56 fixtures with deterministic new IDs. The same original fixtures participate
in playback. Both guests receive a simulated 60 Hz delta with no pacing delay.
Warm up idle, sequence 1 and Sparkles FX clip 33 before collecting results.
Discard eight initial frames per workload and retain 160. Advance the sequence
every 40 measured ticks, excluding the Go commands. Stop each clip and allow
120 ticks for release. Parameter delta messages verify playback activity.
The worker alternates selections of 40 elements and adjusts red on the active
selection. Discard four commands and retain 40 per operation.

The `runtime` JSON reports milliseconds. Frame samples include a guest tick
and copying publications to the worker (native arrays for the demo,
length-prefixed bytes for WASI). `ticks` isolates the
tick call, `hz` estimates maximum worker throughput and `overBudget` counts
samples exceeding 16.67 ms. No rendering or page messaging is measured.
Command samples include encoding, dispatch and waiting for successful
completion. The measured loops reject file payload I/O and observed JSPI
promises. Startup, clip setup and release are separate.

`loadMs` covers obtaining the engine module through instantiation. Streaming
compilation (`compileMs`) overlaps the local HTTP transfer (`fetchMs`).
Do not sum them. `wasmBytes` covers the main Wasm response only. The
`open` row measures engine creation including any storage work.
`pagesStart` and `pagesEnd` measure guest linear memory capacity in 64 KiB
pages after opening and after all commands. Browser and JavaScript memory,
live allocations and worker bundle download are outside these metrics.

### Playback in the browser demo

Use the matched non-WASI release package above for `WASI_BASELINE`. Start
with the repository setup, bridge, types and experiment dependencies installed.
Run from the repository root with Binaryen 130 on PATH. This creates an
experimental preview under `webui/dist/probe`. Never deploy this directory.

```sh
set -eo pipefail
(cd experiments/wasi-storage && WASI_MATCHED=1 WASI_APP=1 sh build-engine.sh --release --revised --p1)
node scripts/copy-browser-demo-audio.mjs
node experiments/wasi-storage/build-app.mjs
pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/app.config.mjs --workers=1 | tee experiments/wasi-storage/out/app.log
node experiments/wasi-storage/summarize-app.mjs experiments/wasi-storage/out/app.log
```

The app guest preserves initial publications and command IDs. Only boot
supports suspension. Use the trusted playback and programmer workload in
fresh Playwright contexts. This adapter cannot handle general file commands.
The test bundle substitutes a factory and tick recorder in the embedded
worker. Both guests use the same scheduler, decoder and visualizer.

Each rotation changes host order. Each session warms sequence 1 for six
advances, then measures twelve Go commands alone and twelve with alternating
40-element selections and red edits. Each iteration waits up to the next
one-second boundary unless commands take longer. The summary gives median
and nearest-rank p95 pairs, with individual run values for renderer submission
rate and parameter update counts. Page callback intervals and visualizer
submission rates measure separate loops. Neither measures GPU presentation.

### Phase 3 parity and profiling

Use the same two release builds as above. From the repository root run the
four hosts once in each order, then profile only the synchronous variants.

```sh
export WASI_PARITY=1
WASI_REVERSE=1 pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/engine.config.mjs
pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/engine.config.mjs
WASI_PROFILE=1 pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/engine.config.mjs --grep sync
node experiments/wasi-storage/summarize-profile.mjs experiments/wasi-storage/test-results/*sync*/worker-profile.json
unset WASI_PARITY
```

Parity mode skips the memory control for every host. After the ZIP check,
alternate cue 1.5 and 1.1 in the verification worker. Discard repeats 0–3
because the first tick can still process the GDTF upload. Repeats 4–13
must have no payload reads or writes and no observed JSPI promises. Take the
median of those ten `ms` values per worker. Use the unprofiled runs for timing.

Chromium profiling adds a `worker-profile` trace attachment per test.
The summary matches worker marks to V8 profile IDs and counts sampled leaf
frames, including idle and unattributed program samples. Inspect source
locations against the same generated worker bundle. Counts are not durations.
`chunkCopy` times only the P3 adapter's conversion of outgoing guest chunks
to typed arrays. It excludes copies within generated bindings and OPFS.
See the [plan](../../docs/browser-demo-storage-plan.md#phase-3-parity-results)
for results and limits.

### Phase 3 release measurements

Chromium 160.0.8195.19 on Linux passed all nine release runs. Each repetition
ran the rows in order. Times are milliseconds, with medians except for the
three individual OPFS saves. Open refers to an existing revision after conversion.

| Host | Open | OPFS saves | Save median | Memory save | Reload | ZIP export |
| --- | ---: | --- | ---: | ---: | ---: | ---: |
| P3 streams | 7,884 | 1,726 / 1,831 / 1,989 | 1,831 | 1,440 | 8,039 | 18,140 |
| P1 streams | 4,457 | 1,770 / 1,733 / 1,543 | 1,733 | 1,143 | 5,247 | 15,331 |
| P1 synchronous handles | 4,623 | 2,116 / 1,535 / 1,434 | 1,535 | — | 4,646 | 11,063 |

All cue saves read about 680 KB and wrote about 2.03 MB without touching the
unchanged track. Each run verified publication order, fresh-worker reload,
GDTF upload and the exported cue and audio. The P1 ZIP response closes the
temporary writer before opening the archive for reading. The initial P1 runs
failed export until this change.

The P3 rerun reused the Phase 2c release guest with the command loop inline.
P1 compiled the same loop from the extracted module. The worker and shared
path operations were rebuilt for both. Compare hosts within this run because
the P3 control itself was faster than in Phase 2c. Fixed order, three samples
and overlapping save ranges limit conclusions about save speed. Both P1 hosts
consistently opened and reloaded faster. Synchronous handles reduced the
observed JSPI promises during export from 7,328 on P1 streams to 90, with
the same P1 binary. These counts include I/O and cannot isolate JSPI overhead.

### Phase 2c release measurements

Three repetitions per configuration on the same two-CPU Linux host, with
Chromium 160.0.8195.19 and the tool versions listed below. The hash-only build
ran first, then the earlier release binary, then the shared-encoding build
alternating uncached and cached runs. Each row uses a fresh fixture per run.
The first two builds used their corresponding stage markers. The last two
rows used identical WASM. Times are milliseconds.

| Configuration | OPFS 1 | OPFS 2 | OPFS 3 | OPFS median | Memory median |
| --- | ---: | ---: | ---: | ---: | ---: |
| Phase 2b rerun, `8dbbded0` | 5,402 | 5,717 | 5,654 | 5,654 | 3,864 |
| Reuse state hash, `78efd5de` | 5,346 | 4,127 | 4,049 | 4,127 | 3,166 |
| Also share gzip payload, `75d0dccd` | 2,910 | 3,050 | 2,933 | 2,933 | 1,862 |
| Also reuse directory handles | 2,694 | 2,665 | 2,422 | 2,665 | 2,021 |

The final OPFS median was 53% lower than the rerun. The earlier baseline
below was 4,495 ms. Three runs and fixed ordering give directional evidence
only. In particular, the difference between the first two rows exceeds the
730 ms median cost of the second hash, and the memory control did not get
faster with directory caching.

The final OPFS saves spent a median 634 ms on the canonical hash and 554 ms on
serialization and gzip. Sharing the payload reduced stream writes from 50–51
in the rerun to 40. Caching reused 193 of 216 parent lookups, reducing the
median accumulated wait for those lookups from 322 to 52 ms. There were still
132 file lookups. The final median revision open was 10.71 s, cue edit 0.79 s,
reload 10.58 s and ZIP export 22.81 s.

Every cue save read about 680 KB, wrote about 2.03 MB and touched zero media
bytes. Each destination still gets its own file. All 12 runs checked the
new revision, retained asset ID, cue, 16 MiB media, fresh-worker reload,
GDTF upload and ZIP contents. These are command timings outside the UI.

### Phase 2b release measurements

Three runs passed on Linux with two CPUs, Chromium 160.0.8195.19, Playwright
1.66.0, Rust nightly 2026-12-08, jco 1.44.0 and preview3-shim 0.15.1.
Each run used a new OPFS root. The memory edit always ran first, so the
paired differences include ordering, compilation and scheduling effects.

| Cue save in milliseconds | Run 1 | Run 2 | Run 3 | Median |
| --- | ---: | ---: | ---: | ---: |
| Direct OPFS | 4,586 | 3,898 | 4,495 | 4,495 |
| Memory | 3,022 | 2,975 | 3,400 | 3,022 |
| Paired difference | 1,564 | 922 | 1,095 | 1,095 |

| Selected save intervals, independent medians in ms | OPFS | Memory |
| --- | ---: | ---: |
| Hash before draft and again for the clean baseline | 1,130 | 1,105 |
| Draft through sidecar | 679 | 526 |
| Stage immutable revision | 603 | 571 |
| Publish revision | 343 | 191 |
| Discovery through sidecar | 561 | 433 |
| Open history, collect and rebind draft combined | 591 | 150 |

Every OPFS cue save read about 680 KB and wrote about 2.03 MB, including
three compressed snapshots of about 677 KB each and 1,606 bytes of metadata.
All six saves verified the changed cue in the selected snapshot and reused the
unchanged 16 MiB track without reading or writing media in the command.
Reload, fixture upload and ZIP verification passed in every OPFS run.

The OPFS save used 140 adapter opens, 216 parent directory lookups, 132 file
lookups, nine write streams and 49–52 writes. Parent and file lookup waits
combined ranged from 486 to 697 ms. Stream writes accumulated 181–453 ms.
There were 264–271 promise-returning JSPI calls, with 1.32–1.82 s of aggregate
promise lifetime. Final drain took at most 1.8 ms. These overlapping counters
cannot be subtracted from the wall clock to derive CPU time.

Median OPFS durations were 9.83 s for standalone open, 17.33 s for conversion,
9.86 s for revision open, 0.77 s for cue edit, 9.87 s for reload, 0.37 s for
saved JSON, 0.07 s for GDTF and 22.29 s for export. This is an instrumented
engine experiment outside the UI. The historical debug run below used fewer
probes. Treat the comparison as directional.

### Debug measurements for the revised engine

Two runs passed on Linux with Chromium 160.0.8195.19, Playwright 1.66.0,
Rust nightly 2026-12-08, jco 1.44.0 and preview3-shim 0.15.1. The second
run recorded the following values. This is an unoptimized WASI P3 debug build
with JSPI and the direct OPFS host. Each open starts after module loading.

| Operation | Read bytes | Written bytes | Elapsed seconds |
| --- | ---: | ---: | ---: |
| Open standalone fixture | 17,176,645 | 17,495,943 | 43.61 |
| Convert on first save | 51,210,210 | 35,787,015 | 71.32 |
| Open revision in fresh worker | 17,454,853 | 677,784 | 41.82 |
| Renumber cue | 0 | 0 | 5.07 |
| Save cue change | 680,280 | 2,032,942 | 39.28 |
| Reload in fresh worker | 17,454,991 | 677,898 | 50.01 |
| Request saved JSON | 677,142 | 0 | 3.10 |
| Upload GDTF | 0 | 7,020 | 0.22 |
| Export ZIP | 66,594,054 | 49,816,129 | 37.02 |

The cue save read and wrote zero media bytes. It wrote 677,112 bytes each
for the draft snapshot, immutable snapshot and discovery copy, plus 1,606 bytes
of metadata. The unchanged 16 MiB track retained its asset ID and passed
byte-for-byte verification after reload and in the ZIP. Conversion, open and
export still touch media.

## Nightfall P3 integration

After installing the dependencies and Rust targets below, run `sh build-engine.sh` from this directory, then `npm run serve` and visit http://127.0.0.1:49386/engine.html. The build needs the prototype commit in local Git history. It prints the temporary source and target directory for cleanup after the build. Generated bindings and the unoptimized engine stay in ignored `out/engine/`.

The build exports commit `6d45278f` into a temporary directory. The baseline preparation script substitutes a WIT resource for the original P1 ABI. In this experiment thread-local state disappeared between exported calls. The script also releases the Rust temporary file before promotion. Otherwise rename waited for a write stream whose descriptor was still open in the suspended guest. The host serializes writes by path and drains pending writes before rename. This only covers the sequential test.

The first worker opens the bundled demo via BrowserEngine, renumbers cue 1.1 to 1.5 and issues SaveShowfile. A second worker opens the saved show from the same OPFS root. The track at the existing Lo-fi path is 16 MiB of synthetic bytes. This checks storage integrity, not audio decoding. The GDTF comes from the prototype's pinned gdtf-rs dependency. The test exercises Rust commands and API handlers directly, outside the application UI and service worker.

| Operation | Unchanged track bytes submitted to OPFS |
| --- | ---: |
| Open and create draft | 16 MiB |
| Renumber cue | 0 |
| Save and replace working draft | 16 MiB |
| Save and stage named show | 16 MiB |
| Save and back up previous show | 16 MiB |
| Reopen saved show | 16 MiB |
| Stage export | 16 MiB |

Two Chromium runs each wrote 48 MiB of unchanged audio and about 2 MiB of other files during Save alone. Seeding, opening, reloading and exporting are separate measurements. These are bytes passed to writable streams, excluding browser-internal copies. In the prototype, draft.rs prepares a new working directory, save.rs stages the saved copy and backup.rs copies the previous show. The WASI fallback in backup.rs uses ordinary file copies for all three. The small probe below intentionally keeps its media outside the replaced directory, so its one-byte result measures a different workload.

To reduce these writes, give immutable media a stable identity that drafts, snapshots and backups can share. Keep the existing desktop archive paths at export. Test replacing a track and restoring a backup before enabling cleanup. Changing the WASI target alone cannot eliminate copies explicitly requested by the guest.

## Standalone probe

Run from this directory in the Nightfall checkout with its pinned Rust nightly.

```sh
rustup target add wasm32-wasip1 wasm32-wasip3
npm ci --ignore-scripts
npm run build
npm run serve
```

Open http://127.0.0.1:49386/ in a JSPI-capable browser. The test automatically creates one random OPFS directory per candidate, uses three fresh dedicated workers in sequence and removes the directory on completion. A failed candidate stops early. The test only runs the local trusted probe. Both direct hosts implement just the operations this trusted guest uses. Never run user-supplied modules. Select individual cases with ?target=p3-direct or ?target=minimal. The expensive ?target=ordered case runs only when explicitly selected.

## Observations on December 20, 2026

Tested in Chromium 159 on macOS with Rust nightly 2026-12-08. Upgraded jco 1.43.0 to 1.44.0, preview3-shim 0.15.0 to 0.15.1 and preview2-shim 0.32.0 to 0.32.3. Kept preview1-shim 0.0.1. Retested the original binaries before rebuilding. The upgrade did not change either baseline failure.

Each run creates or reopens a 16 MiB track, reads its last 4 KiB, increments a one-byte snapshot in a staging directory, checks the staged value, replaces the previous directory, reads the promoted snapshot and counts root entries. The worker checks the resulting revision directly in OPFS. The track sits outside the replaced directory to isolate adapter overhead from Nightfall's own asset copies.

| Candidate | Observed result | Storage API bytes on each subsequent run |
| --- | --- | --- |
| P3 with jco JSPI mode and official OPFS adapter | Rust read an empty string immediately after staging 1, before rename | Failed on first run |
| P3 with a one-byte read_exact control | UnexpectedEof | Failed on first run |
| Official P3 with a diagnostic wait before open | Revisions 1–3 persisted | 16,777,217 read, 117,440,519 written in this run |
| Same P3 component with direct OPFS | Revisions 1–3 persisted | 4,099 read, 1 written |
| Official P1 OPFS adapter | Revisions 1, 2 and 3 persisted | 16,777,217 read, 16,777,217 written |
| Same P1 binary with direct JSPI | Revisions 1, 2 and 3 persisted | 4,099 read, 1 written |

Counters cover Blob.arrayBuffer and writable stream writes for both official adapters and direct P3. Direct P1 counts sync access handle reads and writes. These are logical payload bytes, excluding metadata, the independent verification read and physical storage effects. Direct reads include 4,096 track bytes and three single-byte checks. Both official adapters load the tree into memory. Automatic flush scheduling can vary. The ordered P3 run submitted about 2.47 GiB of writes when creating the 16 MiB fixture, so it is disabled by default.

## Reproducing the race

The minimal component writes one byte and reads the file back immediately. The browser trace shows open, write started, reopen, write completed. The assertion received an empty string. Running the browser shim in memory under Node also reproduced this and showed a zero-length file at reopen. Making openAt wait for the preceding writeViaStream promise fixed the sequential case. This isolates an ordering problem without establishing which layer is responsible for enforcing the order.

Wasmtime 51.0.2 passed the minimal, full and fixed-length controls three times using the same components and separate temporary directories. To repeat after building, use a Wasmtime executable on PATH.

```sh
set -e
for kind in minimal p3 fixed; do
  dir=$(mktemp -d)
  for revision in 1 2 3; do
    wasmtime run -C cache=n -S p3 --dir "$dir::/data" "out/$kind.wasm"
  done
done
```

The direct P3 host supplies typed descriptors before jco loads the component. It reads Blob slices and writes streams directly into OPFS. The ordered control waits globally before every open. Direct P3 waits on writes to the requested path. Both can deadlock if the guest keeps a relevant stream open. A production host needs descriptor lifetime and write completion tests.

## Implications

Both direct hosts avoid whole-tree synchronization. P1 can keep the prototype's existing ABI. The P3 reactor above demonstrates generated bindings with a typed session and serialized calls. In Chromium, the integration test verified the uploaded GDTF byte for byte and extracted the ZIP to check the renumbered cue and all media bytes.

The browser lacked directory move. The P3 fallback moves files individually through nested folders, with no atomicity or recovery. Tests do not cover power loss, quota failures, descriptor rights, general errno mapping or other browsers.
