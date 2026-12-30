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

The example measures mean virtual scan construction time over 10,000 batches of one or four projectors. Sample bytes refer to initialized sample payload, excluding capacity and allocator overhead. Measure actual engine publication gaps during patch and save, client bandwidth, memory and GPU time once the application consumes the snapshots. The isolated scan timings cannot set those thresholds.

One development-profile run on the four-CPU Linux x86-64 cloud workspace gave the following averages. Use these as scale estimates. The workload includes allocation but excludes transforms, validation and transport.

| Pattern | One projector | Four projectors | Sample bytes for four |
| --- | ---: | ---: | ---: |
| Fan | 161 ns | 553 ns | 3,216 |
| Circle | 483 ns | 2,003 ns | 3,216 |
| Disconnected | 114 ns | 670 ns | 3,312 |

## LaserCube status

On the same network as an emission-inhibited device, run `node scripts/lasercube-status.mjs <device-ipv4>` with a single address. The diagnostic sends one byte (`0x77`) to UDP port 45457. It accepts a successful version 0 full-info response of at least 64 bytes. It never sends point data, rate changes or output commands. The result includes the serial number, so redact it before sharing. An output flag cannot confirm the physical interlock or emission state.

The cloud workspace received connection refusals and no device reply. The loopback test uses synthetic data and checks the outgoing command. Both MK2s still need local identification, firmware and buffer readings and a sanitized real response. Before commissioning, separately measure stop latency with queued points, failover behavior and device watchdog protection under qualified supervision.

## Adapter evidence

The [laser-dac 0.14.3 manifest](https://docs.rs/crate/laser-dac/0.14.3/source/Cargo.toml) declares MIT licensing. Recheck bundled libraries, redistribution and platform drivers for the selected features. No DAC library is linked into these prototypes.

| Candidate | Evidence and next check |
| --- | --- |
| LaserCube Ethernet | The network backend implements FIFO streaming. The diagnostic follows the [status parser](https://docs.rs/crate/laser-dac/0.14.3/source/src/protocols/lasercube_network/status.rs). Verify the two units separately and compare encoded samples before selecting a transport. |
| IDN | The upstream software simulator can exercise discovery and packet handling. Check an independent receiver before drawing interoperability conclusions. |
| Ether Dream | FIFO streaming is available. Verify occupancy feedback, cancellation and timing on hardware. |
| Helios and USB DACs | The crate uses rusb for Helios and LaserCube USB. Helios frame swaps need a lower-level investigation into automatic repetition. Compare Nightfall's existing nusb support and driver requirements on each desktop platform. |
| FB4 | Direct streaming access and redistribution rights remain unknown. Obtain vendor interface documentation before scheduling implementation. DMX or Art-Net content triggering alone does not qualify. |
