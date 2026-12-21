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

This is a storage microbenchmark with synthetic snapshot bytes. The next step is to exercise the revised app-runtime save path in the full browser engine. Record seed, open, edit, save, reopen, restore and export separately. The older engine below remains a comparison point. Fetch its source first in a shallow checkout with `git fetch origin claude/demo-reset-download` and verify that `git rev-parse --verify 6d45278f^{commit}` succeeds.

## Revised full-engine probe

Run from the repository root after the history setup above. The build needs the
prototype commit, the parent of `44607d47` and the demo snapshot in Git LFS.

```sh
(cd experiments/wasi-storage && sh build-engine.sh --revised)
pnpm run test:webui-playwright --target embedded-demo --vite-mode preview --config ./experiments/wasi-storage/engine.config.mjs
```

The build adapts the revision commit's lifecycle changes to the prototype's
separate storage crate. It takes the history crate, history module and snapshot
storage module from the current checkout, retaining the prototype's WASI staging
names and public entry points. Rebuild after changes. Both modes write to the
same ignored output directory.

The first worker converts a standalone show to revision storage. It seeds the
same 16 MiB synthetic track as the baseline plus a one-byte placeholder for the
second track required by snapshot validation. The second worker opens the
converted show and renumbers and saves the cue. The saved head must advance
while retaining the track ID. The save must issue no payload reads or writes
under `assets/` or `timeline-audio/`. The last worker checks the cue, media
bytes, uploaded fixture and exported ZIP.

The Playwright attachment `engine-io` records elapsed milliseconds including
pending writes and logical bytes by guest path. Temporary writes appear under
their original names. Direct fixture setup and independent verification reads
fall outside guest counters. These measurements exclude browser-internal copies.

### Chromium measurements for the revised engine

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
export still touch media. Investigate the save duration separately in an
optimized build before drawing conclusions about responsiveness.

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
