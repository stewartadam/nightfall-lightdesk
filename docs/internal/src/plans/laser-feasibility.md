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

On the same network as an emission-inhibited device, run `node scripts/lasercube-status.mjs <device-ipv4>` with a single address. The diagnostic sends one byte (`0x77`) to UDP port 45457. It accepts a successful version 0 full-info response of exactly 64 bytes. It never sends point data, rate changes or output commands. The result includes the serial number, so redact it before sharing. An output flag cannot confirm the physical interlock or emission state.

The loopback test uses synthetic data and checks the outgoing command. The LAN results below come from the operator's redacted report. Separately measure stop latency with queued points, failover behavior and device watchdog protection under qualified supervision.

## MK2 commissioning record

The cloud workspace received `ECONNREFUSED` on UDP 45457 and HTTP 503. On the operator's LAN the left MK2 answered the first discovery ping in LaserOS mode and passed all three subsequent full-info reads on 2026-12-31 at 11:13:47 UTC. The second unit was offline.

| Left unit | Operator observations across three reads |
| --- | --- |
| Model number, firmware, connection | 10, 2.2, Ethernet client |
| Current and maximum point rate | 35,000 points/s each |
| Free and total buffer | 8,000 of 8,000 points free |
| Temperature and errors | 22 °C, no thermal flags, zero reported packet errors |
| Output and interlock flags | Both false. Physical state unverified. |
| Status round trips | 5.28, 5.23 and 7.98 ms |

Initial enrollment established a private baseline. Identity after an address change remains untested. Neither unit is qualified for live operation. No optical measurements were taken. At the reported rate, a full buffer represents about 229 ms of samples. This calculation and the status round trips cannot establish blackout latency. At 30 Hz the mathematical budget is 1,166 points per cycle. Keep the virtual rehearsal at 30,000 points/s and 1,000 points until the actual scanner limits are validated.

### Ethernet mode comparison

On the operator's LAN the second MK2 returned an Ether Dream TCP greeting and a UDP discovery announcement. Both reported protocol 2, light engine ready (0), playback idle (0), source 0, all flags clear, zero buffered points, zero current point rate and zero point count. Discovery advertised hardware revision 1, software revision 202, an 8,000-point buffer and a maximum rate of 35,000 points/s. Keep revision 202 as reported until the device firmware is independently confirmed.

The two units advertised the same capacity and maximum rate. The comparison spans different projectors. No same-device identifier comparison was requested, so `laserOsComparison` was null. The Ether Dream idle rate of zero is expected. The [laser-dac 0.14.3 status decoder](https://docs.rs/crate/laser-dac/0.14.3/source/src/protocols/ether_dream/dac/mod.rs) retains the protocol byte and the [backend](https://docs.rs/crate/laser-dac/0.14.3/source/src/protocols/ether_dream/backend.rs) uses nonzero advertised limits. This source review and the operator's read-only probe support testing Ether Dream first. Neither establishes streaming, blackout latency or physical safety.

The [MK2 manual](https://wiki.laseros.com/docs/guides/ultra-mk2-pro-manual/#ether-dream-control-mode) says Ether Dream mode applies on-device image setup, colour balance and Safety Zone to incoming points. Verify the resulting geometry and masks against Nightfall's preview before qualification. Record each mode separately. The [Ether Dream protocol](https://ether-dream.com/protocol.html) defines initial status on TCP connection and discovery metadata over UDP. Check which fields the MK2 implements before assuming parity with a dedicated DAC or reusing a LaserOS identity. Keep the native LaserOS inventory as evidence for that mode only.

With emission physically inhibited and other controllers disconnected, select Ether-Dream on the MK2. The unit restarts. Confirm the displayed address and set `CUBE_IP` accordingly. Run from the same LAN with Node.js 24.2 or later.

```sh
node scripts/etherdream-status.mjs "$CUBE_IP"
```

Append the private LaserOS inventory path only when comparing the same physical unit across modes. The probe listens for a 36-byte UDP announcement on port 7654 from the specified IP for up to 3.5 seconds. It briefly occupies a TCP connection on port 7765 to read the initial 22-byte greeting without sending commands. The report excludes IP and hardware addresses. Either missing channel produces a nonzero exit code with the other channel's findings intact. A missing broadcast can reflect LAN filtering or device behavior. Treat a different identifier as a reason for independent verification. Never bind across modes by IP alone.

In standard status replies, light engine 0 means ready and playback 0 means idle. Point rate can be zero while idle. Compare the advertised maximum rate and capacity to the native baseline instead. Neither channel proves emission state, blackout latency, control of buffered points or safe reconnect behavior.

### Virtual results

In the offline rehearsal each synthetic route produced 363 points, including 34 blanked points, in three in-memory datagrams (3,642 bytes per route). Maximum dwell was one sample. These results describe the virtual scanner only.

### Read-only Ethernet inventory

Run these commands on a computer attached to the same Ethernet network as the physically inhibited device. Store the inventory outside the repository. Use a private directory on a local disk. The record contains IP addresses and serial numbers. The tool creates a new file exclusively and refuses to overwrite it. Standard output contains a shareable summary without those identifiers. The endpoint must answer the LaserCube UDP status protocol. HTTP reachability alone cannot establish that.

The first LAN run timed out after one request. The cause remains unknown. The [manufacturer's Ultra MK2 UDP specification](https://wiki.laseros.com/developers/udp-streaming-protocol.pdf) §§2–4 requires **Control Mode → LaserOS** for this protocol, including over Ethernet. The [MK2 manual](https://wiki.laseros.com/docs/guides/ultra-mk2-pro-manual/) describes Ether Dream as a separate control mode. A working web interface does not imply that the UDP service is active.

Set `CUBE_IP` to the device's Ethernet IPv4 address and use Node.js 24.2 or later.

Check the control mode on the display first. With output physically inhibited and other controllers disconnected, test liveness with `node scripts/lasercube-status.mjs --ping "$CUBE_IP"`. This sends only the stateless 0x27 ping to UDP 45456, with up to three retries on silence. A positive response confirms only a discovery reply. If it times out in LaserOS mode, check the selected network, local network permissions and firewall.

Full-info reads clear the device's packet-error count on firmware 2.2 and later. On earlier firmware both output state and packet errors are unknown and enrollment is refused. Avoid polling during another controller's session.

```sh
node scripts/lasercube-commission.mjs record "$HOME/cube-single.json" "$CUBE_IP"
node scripts/lasercube-commission.mjs check "$HOME/cube-single.json" "$CUBE_IP"
```

For an address-change test, use the new address in the check command. A match requires the same serial in the same role. A changed model, firmware, rate or FIFO capacity requires investigation. For the pair, create a separate private file using both addresses in left, right order and supply both in that same order on every check. Never assign by discovery order.

Three full-info sampling rounds pause for 250 ms and stop on any failed sample. No discovery broadcast, point stream, enable, stop or rate command is sent. The inventory requires stable, distinct identities, an MK2 model label, Ethernet mode, sufficient reported maximum rate for 30 kpps, a nonzero valid current rate, an empty reported FIFO, disabled output and no reported thermal or packet fault. An unrecognized model string requires independent verification. The reported interlock bit is recorded without inferring the physical state. These checks cannot establish exclusive control, beam termination or permission to operate.

### Offline rehearsal

```sh
node --test scripts/lasercube-*.node.test.mjs
cargo run -p nightfall-laser-processing --example lasercube_rehearsal
```

The rehearsal sends nothing to a device. It uses the same wave as the scan processor on two synthetic routes, with a horizontal reflection followed by a quarter turn on the right. It checks the 12-bit XYRGB round trip in memory, forces dark RGB for blanked travel, checks the full cycle after rounding and refuses a partial FIFO fit. The rehearsal uses conservative 140-point packets. The Ultra MK2 UDP specification §5.1 reserves header bytes 1 and 3 as zero. Only byte 2 advances for each sample-bearing packet. This differs from the laser-dac 0.14.3 packetizer. A full-scale fan can exceed the current virtual step limit after rounding. Keep this rejection visible instead of relaxing the scanner checks.

The fixture disconnects with a write awaiting acknowledgement and a second cycle queued. The independent peer retains its session until the group check. Group failure then revokes both, and a late receipt after reconnect cannot revive the previous session. These are simulated conditions.

### Independent observations

Use the [controlled review procedure](lasers.md#controlled-test-review-before-phase-5) before any optical testing. A qualified operator must supply the measurements. Keep the source observations and review record private alongside the inventory.

```sh
node scripts/lasercube-measurements.mjs "$HOME/cube-pair.json" "$HOME/cube-observations.json"
```

The input JSON contains a nonempty `conditions` string describing the setup, instrumentation, calibration revision, independent protections and timebase. Each entry in `devices` supplies the matching `role`, `serial`, `firmware`, booleans `previewMatched` and `reconnectStayedDark`, and a `stops` array. Each observed stop needs `kind` (blackout, linkLoss or watchdog), `queuedPoints`, `triggerMs` and independently observed `darkMs` on the same monotonic clock. Include a buffered observation of every kind per device. Preserve unknown or failed results. A missing darkness timestamp prevents calculation.

For two units, include booleans `distinctRouting`, `mirrorMatched`, `phaseMatched`, `isolation`, `groupBlackout` and `explicitRecovery`. Provide at least two ordered `markers` with paired `leftMs` and `rightMs` from a common optical clock. Positive skew means the right unit lagged. Drift in ppm is the first-to-last change in skew divided by elapsed left time, multiplied by one million. A complete report still requires qualified acceptance for its intended use. The analyzer does not certify thresholds.

## Adapter evidence

Source review of the [laser-dac 0.14.3 manifest](https://docs.rs/crate/laser-dac/0.14.3/source/Cargo.toml.orig) found an MIT license and default features that include USB, audio and ASIO. Native playback pins this version with defaults disabled and only the Ether Dream feature enabled. The scheduler experiments remain tests.

### Native Ether Dream rehearsal

With the service stopped, run `node scripts/etherdream-status.mjs <IPv4> --record <fixture-uid> <new-file>` on the local network to enroll one idle projector. The script reads the unsolicited TCP greeting and the UDP announcement. It requires idle protocol 2 observations on both channels. It writes an exclusive private file (0600 on Unix) with a full-field exclusion, so every lit scan initially fails the mask check. Confirm the device locally, configure the intended rehearsal exclusions and increment the calibration revision. For a pair, combine the two verified binding records in the same array. Protect this file with host permissions. The printed report omits the identifier.

Leave `NIGHTFALL_LASER_INVENTORY` unset to avoid starting the worker or opening a socket. To rehearse, allow network input and set the variable on the native host to the path of a private JSON file outside the show and repository. Restart after changes. This example uses synthetic identifiers and an illustrative exclusion.

```json
{
  "version": 1,
  "bindings": [{
    "fixtureUid": "11111111111111111111111111111111",
    "deviceId": "020304050607",
    "hardwareRevision": 1,
    "softwareRevision": 202,
    "capacity": 8000,
    "maxPointsPerSecond": 35000,
    "calibrationRevision": 1,
    "exclusions": [{"min": [-1, -1], "max": [1, -0.5]}]
  }]
}
```

Use the virtual projector's compact UUID and the six discovery identifier bytes as uppercase hex without separators. Verify them locally. The public status report omits the identifier. The revision labels a configuration and confers no approval. Masks use normalized projector XY after projection. A lit crossing inhibits the complete scan.

The worker listens for protocol 2 broadcasts on UDP 7654. Require a matching, idle announcement younger than three seconds. Treat conflicting address claims as a latched fault. Broadcasts are unauthenticated. Check the native log for `Laser rehearsal status` transitions or read `LaserOutput::reports()` on the host.

The simulated profile allows 1,000 points per cycle at 30,000 points/s and 30 Hz, with a 500 ms publication lifetime and a synthetic 5 ms stop allowance. These numbers do not qualify an installation. No points are transmitted. Exercise both crates with `cargo test --locked -p nightfall-laser-playback -p nightfall-laser-processing --all-targets`.

### Frame API experiment

Run `cargo test -p nightfall-laser-processing --test frame_api`. The real 0.14.3 scheduler drives an in-memory FIFO with the Ether Dream scheduling profile. The fixture reports an empty queue and controls each write response. Its 50 ms synthetic publication deadline exercises the boundary deterministically. It measures neither scheduler latency nor physical buffering.

| Scenario | Observed at the simulated backend |
| --- | --- |
| Optimized wave at 30 kpps | With startup blanking and colour delay set to zero for comparison and an empty transition, every point matched across repeats and a colour change at a cycle boundary. |
| Publisher stalls | The final filter preserved XY and blanked subsequent output after expiry. An in-flight write was already beyond the filter. |
| FIFO returns WouldBlock across expiry | The [network FIFO scheduler](https://docs.rs/crate/laser-dac/0.14.3/source/src/presentation/output_model/network_fifo.rs) offered the identical lit chunk again. The test deliberately reproduces this failure. |
| Disarm while blocked | The mock received shutter close before any retry. The session requested backend stop at teardown. Previously accepted data was outside the mock's control. |
| Simulated disconnect | With reconnect disabled, a write error ended the session as disconnected. |

Reject a filter-only design. The [Ether Dream backend](https://docs.rs/crate/laser-dac/0.14.3/source/src/protocols/ether_dream/backend.rs) implements shutter changes as a no-op. Its stop command is separate. A streaming callback alone cannot establish cancellation either.

### Guarded FIFO experiment

The same test command runs the control and guarded cases. The wrapper checks each attempted write against one immutable publication, including retries after the scheduler has cached the points. It checks the session's revocation flag, exact sample order, fixed rate and remaining time. The queue estimate counts all accepted points because this mock has no drain feedback. A blocked attempt consumes no space. The simulation caps chunks at 300 points at 30 kpps and reserves a synthetic 5 ms for stop. These values are test inputs only.

The guarded sink received no expired or revoked retries. It rejected a changed cycle without a new publication and preserved fresh points across a loop. With a 25 ms deadline the first 10 ms chunk fit. A second 10 ms chunk plus the 5 ms stop allowance reached the deadline exactly, so the wrapper rejected it. Disarm during backpressure explicitly requested backend stop before shutter close and teardown. A simulated link error also triggered both requests.

An in-flight write could still return success after expiry. The wrapper then requested cancellation, with one lit chunk already accepted. A blocked call cannot be interrupted by a check running on the same thread. Live use remains blocked pending independent cancellation, measured stop and queue behavior, and reliable attribution of mixed-publication chunks. The Frame API hands the FIFO untagged samples. Identical samples alone cannot prove publication identity. Compare the lower-level transport with this guard before choosing a production path. Helios frame swaps remain untested.

### Streaming API review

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
