# Laser feasibility results

{{#include ../includes/human-review-disclaimer.md}}

These [phase 0](lasers.md) prototypes run independently of the desk. They have no path to a physical output. The [layer model decision](laser-layers.md) covers stable identity and the proposed integration points.

## Virtual scans and clocks

Use a centered square from −1 to +1 on each axis, viewed from the projector looking along its beam. Right is positive X and up is positive Y. Projector pose and calibrated optical angles belong to later mapping. At a constant sample rate P, sample i occurs at i/P seconds from presentation start. A visible segment requires both ends to be lit.

| ReferencePattern | Expected scan | Total samples |
| --- | --- | ---: |
| Fan | Traverse X from −1 to +1 at Y = 0 in steps of 1/16, then return blanked. | 67 |
| Circle | Start at (1, 0), advance counterclockwise in 64 equal angular steps and close exactly. | 67 |
| Disconnected | Follow the fan path with blanked travel across the central gap from −0.25 to +0.25. | 69 |

All three cycles start and finish blanked at the same position. Reject a budget even one point short. Compare blanking and order exactly and circle coordinates within 0.000001 across runtimes. These examples omit scanner dynamics, output color, masks and calibration.

The engine owns publication time. The worker owns scan generation and presentation. Use a common monotonic time origin for the native publication and submission checks. Show time controls animation only. The virtual `PublicationWindow` rejects superseded scans, checks the end of queued work including stop latency against both deadlines, and latches expiry even if the next input arrives after a stall. Recreating the window would require a newly authorized session in a physical service. No real timeout has been selected. Qualify buffer cancellation and watchdog behavior independently before deciding one.

## Reproduce the checks

```sh
cargo test -p nightfall-laser-model -p nightfall-laser-processing
cargo check --target wasm32-unknown-unknown -p nightfall-laser-model -p nightfall-laser-processing
cargo run -p nightfall-laser-processing --example scan_baseline
node --test scripts/lasercube-status.node.test.mjs
```

The example measures 10,000 batches of one or four projectors per workload. Sample bytes refer to initialized sample payload, excluding capacity, scratch buffers and allocator overhead.

One development-profile run on the four-CPU Linux x86-64 cloud workspace gave the following averages. Use these as scale estimates. The workload includes allocation but excludes transforms, validation and transport.

| Pattern | One projector | Four projectors | Sample bytes for four |
| --- | ---: | ---: | ---: |
| Fan | 161 ns | 553 ns | 3,216 |
| Circle | 483 ns | 2,003 ns | 3,216 |
| Disconnected | 114 ns | 670 ns | 3,312 |

## Virtual playback baseline

The playback workload generates a wave and a circle, scales both to 80%, rotates them with a different phase per projector and clips against a central exclusion. Each virtual DAC resamples the combined path, checks the 1,000-point budget at 30,000 points/s, checks freshness and consumes a complete cycle. The clock advances at 30 Hz without sleeping. The 100 ms source lifetime and 34 ms deadline are simulation inputs only.

Median of three runs per column on Linux x86-64 with a four-core CPU quota, dev profile, rustc 1.102.0-nightly (0d885462f). Each batch processes all projectors sequentially.

| Projectors | Mean per batch | 95th percentile | Peak output payload |
| ---: | ---: | ---: | ---: |
| 1 | 20.03 µs | 18.24 µs | 8,784 bytes |
| 4 | 76.33 µs | 134.38 µs | 35,136 bytes |

The Phase 3 comparison used three runs of the same dev-profile example per revision on one cloud host. Median p95 went from 21.98 to 30.80 µs for one projector and from 135.75 to 142.77 µs for four. Peak sample storage remained 8,784 and 35,136 bytes respectively. This benchmark exercises the procedural rehearsal. It excludes RGB buffers for imported artwork, GPU persistence and physical transport.

Occasional scheduling delays can pull the mean above the 95th percentile. Investigate a repeatable doubling of median p95 on the same host and workload, or any sample-count change without a corresponding path change. Avoid using wall-clock cutoffs in unit tests. Sending four full sample arrays at the peak size every cycle would cost about 1.05 MB/s per viewer before encoding. Keep samples local and publish compact state.

To qualify integrated performance, repeat the same rig in native and embedded builds. Record engine tick and publication gaps during patch and save, actual bytes per client, resident memory, Visualizer CPU time and GPU timestamps with one and four projectors. These metrics remain open. Isolated processing timings cannot establish device deadlines or rendering performance.

## LaserCube status

On the same network as an emission-inhibited device, run `node scripts/lasercube-status.mjs <device-ipv4>` with a single address. The diagnostic sends one byte (`0x77`) to UDP port 45457. It accepts a successful version 0 full-info response of at least 64 bytes. It never sends point data, rate changes or output commands. The result includes the serial number, so redact it before sharing. An output flag cannot confirm the physical interlock or emission state.

The cloud workspace received connection refusals and no device reply. The loopback test uses synthetic data and checks the outgoing command. Both MK2s still need local identification, firmware and buffer readings and a sanitized real response. Before commissioning, separately measure stop latency with queued points, failover behavior and device watchdog protection under qualified supervision.

## Adapter evidence

Source review of the [laser-dac 0.14.3 manifest](https://docs.rs/crate/laser-dac/0.14.3/source/Cargo.toml.orig) found an MIT license and default features that include USB, audio and ASIO. For a network-only experiment disable default features and select only the protocol under test (`lasercube-network`, `idn` or `ether-dream`). This avoids pulling in ASIO SDK requirements on Windows. No DAC library is linked into these prototypes.

The [stream configuration](https://docs.rs/crate/laser-dac/0.14.3/source/src/config.rs) defaults to blank idle, 1 ms startup blanking, zero color delay and no reconnect. Its backend target buffers can reach 120 ms for LaserCube network, 80 ms for Ether Dream and 50 ms for IDN. These are software targets, not measured cancellation bounds. Graceful shutdown allows a one-second drain. Blackout requires a separate cancellation path.

The [chunk producer](https://docs.rs/crate/laser-dac/0.14.3/source/src/stream/chunk_producer.rs) fills short chunks according to idle policy before applying startup blanking and color delay. A short write can therefore introduce an unplanned move to the blank origin. Reject repeat-last and verify chunk boundaries, including startup and starvation, against the validated point stream. A queue that cannot honor the publication deadline must remain inhibited. Prefer the protocol layer if the streaming interface cannot meet these checks.

For USB the published lockfile selects rusb 0.9.4 and libusb1-sys 0.7.0. The manifest requests vendored libusb on macOS and Windows. Review the [bundled LGPL 2.1 terms](https://docs.rs/crate/libusb1-sys/0.7.0/source/libusb/COPYING), linkage, relinking and notices before distribution. Confirm actual linking on Linux. Nightfall already uses [nusb 0.2.9](https://docs.rs/crate/nusb/0.2.9/source/Cargo.toml.orig) (Apache-2.0 or MIT) for USB DMX and MIDI. Evaluate that option separately if a native USB protocol implementation becomes necessary.

| Candidate | Evidence and next check |
| --- | --- |
| LaserCube Ethernet | The [FIFO backend](https://docs.rs/crate/laser-dac/0.14.3/source/src/protocols/lasercube_network/backend.rs) can return success from stop while disconnected. Never interpret this as proof of beam termination. Verify both units separately against the [status parser](https://docs.rs/crate/laser-dac/0.14.3/source/src/protocols/lasercube_network/status.rs), including independent watchdog and interlock behavior under link loss. |
| IDN | The upstream software simulator can exercise discovery and packet handling. Check an independent receiver before drawing interoperability conclusions. |
| Ether Dream | FIFO streaming is available. Verify occupancy feedback, cancellation and timing on hardware. |
| Helios and USB DACs | The [Helios backend](https://docs.rs/crate/laser-dac/0.14.3/source/src/protocols/helios/backend.rs) requests SINGLE_MODE for one-shot frame writes. Verify the actual firmware stops without another write and check whether the host scheduler resubmits frames. Test driver access on each desktop platform. |
| FB4 | [Pangolin](https://pangolin.com/products/fb4) describes PC streaming for FB4 External and onboard playback. This leaves third-party point access, termination semantics, SDK licensing and redistribution unresolved. Obtain vendor interface documentation before scheduling implementation. DMX or Art-Net content triggering alone does not qualify. |
