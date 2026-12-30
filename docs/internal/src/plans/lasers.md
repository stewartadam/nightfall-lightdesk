# Laser implementation plan

{{#include ../includes/human-review-disclaimer.md}}

The [laser requirements and design](../requirements/lasers.md) describe the operator experience and the four-projector reference show. This plan defines the build order, interfaces and tests. The crate names, module boundaries and failure policies below are proposals. Hardware capabilities remain unverified until measured on the relevant device and firmware.

## Delivery order

Build from virtual playback through controlled hardware commissioning. Research device constraints immediately so they inform the scan model. Keep physical transmission disabled through phase 4. A missing device can delay its own commissioning without blocking virtual development.

### Phase 0 — Architecture and feasibility

1. Trace a fixture from patch through programmer, cue merge, intensity masters and visualizer updates. Identify where to read merged values before DMX encoding. Trace a Board through the layout switcher and a show object through save, undo and deletion.
2. Agree on the coordinate conventions, timing contract and frame ownership below. Prototype a known fan, a closed circle and two disconnected strokes. Record expected path order, winding, blanking and frame boundaries for native and WASM tests.
3. Build the device evidence table described under [hardware qualification](#hardware-qualification). Check existing Rust crates, vendor SDKs, target platforms, licensing and redistribution before choosing adapters. Investigate FB4 access early.
4. Record baseline engine tick time, memory, preview bandwidth, CPU and GPU frame times for one and four virtual projectors. Select representative native and browser machines and set regression thresholds from those measurements. Document which faults require independent hardware protection.

**Exit when** the examples can be evaluated deterministically, the clock and coordinate conventions are documented, and each hardware unknown has a verification method. Leave unavailable measurements explicitly open.

### Phase 1 — Virtual projector and aerial preview

1. Patch an addressless RGB projector, position its aperture in the scene and bind it to a virtual DAC. Add a default virtual zone. Persist fixture, pattern and layer references.
2. Generate a line, fan, circle, tunnel and wave. Implement color, intensity, size, position and rotation. Produce timed points, explicit blanked moves and basic point accounting before building the preview.
3. Add the full-workspace Designer, animated pool and 2D path view. Feed the same processed frame to the virtual DAC and 3D renderer. Start with a single sheet and cone in haze, then render several projectors.

**Exit when** a designer can create, edit, undo, save and reopen a four-projector look in native and embedded browser builds. Check the aperture origin, fan spread, hollow cone and gaps between strokes from several cameras. Verify that switching layouts restores the previous workspace.

### Phase 2 — Desk programming and playback

1. Integrate selection, groups, presets, programmer overrides, intensity masters and cue tracking. Record pattern references and per-layer overrides. Verify release back to the underlying cue.
2. Add clips, quantized launches, FX phase distribution, sequences, timeline seeks, tempo changes and external timecode chase where supported. Start with cuts, fades through black and compatible parameter fades.
3. Build the reference show with a blue fan, mirrored outer pair, staggered spread and rotating rainbow tunnel. Add live triggering from the pool and Boards.

**Exit when** the show replays from the start and from a seek with matching layer values at the same show time. Check interrupted fades, loops, master changes, simultaneous layers and stop/restart. The browser demo must work without external devices.

### Phase 3 — Designer and scan fidelity

1. Add vector editing, additional generators and animation controls. Prioritize paths useful for aerial effects. Evaluate ILDA and SVG import against representative files.
2. Implement path optimization, device-specific timing compensation, per-layer cost reporting and the scan inspector. Add budgeted crossfades and compatible path morphs after transition validation is in place.
3. Add scene intersections, occlusion, persistence and quality controls. Compare idealized geometry with processed scans. Limit surface rendering to what helps aim and understand aerial beams.

**Exit when** designers can identify an expensive path, edit it and see the change in refresh and dwell. Check that optimization preserves blanked gaps, color boundaries and intentional drawing order. Compare the reference show with phase 0 performance baselines.

### Phase 4 — Calibration, zoning and failure behavior

1. Implement named zones, mapping, correction, masks and 3D exclusions. Add the engineering view, device monitor and a versioned record of calibration and binding changes.
2. Implement the output lifecycle against a simulated transport. Inject stale data, repeated points, malformed scans, slow consumers, queue saturation, disconnects and delayed acknowledgements.
3. Exercise blackout while every queue is full. Replace the show, change calibration, restart a worker and reconnect a device during playback. Verify that old frames cannot return after recovery.

**Exit when** the virtual fault matrix passes, the monitor explains every inhibition and the required independent protections and controlled test procedure have been reviewed. This gate permits controlled hardware testing only.

### Phase 5 — LaserCube MK2 commissioning

1. Verify the Ethernet interface on one of the two available MK2s. Start with identification, capability checks and communication with emission inhibited. Confirm the device identity survives address changes.
2. Under qualified supervision with independent safeguards and controlled beam termination, compare a known test pattern with the preview. Measure buffering, stop latency, watchdog behavior and reconnect behavior. Record firmware and test conditions.
3. Bind both units. Verify distinct routing, mirrored patterns and phase offsets. Measure start skew and sustained drift. Interrupt one connection and verify isolation, group blackout and explicit recovery.

**Exit when** each tested configuration has documented results, including failures and limits, and a qualified review accepts its intended use. Keep unsupported configurations unavailable for live output.

### Phase 6 — Additional devices and touring workflows

Apply the same adapter contract and tests to Ether Dream, then Helios, then individual USB DACs as available. Decide FB4 scope from the phase 0 evidence. Extend synchronization tests to mixed devices. Rebind the reference show at a second virtual venue and verify that programming survives while installation approval resets.

**Exit per adapter** requires results on real hardware. Simulated coverage can ship for development with the physical path disabled. Revisit shared canvases, advanced mapping and projected graphics separately if aerial design needs justify them.

## Crate layout and data flow

Proposed paths under `crates/` group work by responsibility. Start with modules inside each crate and split adapters only when platform or dependency constraints require it.

| Crate | Proposed modules | Owns |
| --- | --- | --- |
| `laser-model` | `pattern`, `layer`, `projector`, `zone`, `frame`, `capabilities` | Serializable asset definitions, stable references, typed coordinate spaces, point and frame metadata, device limits and diagnostic reason codes. No ECS or I/O. |
| `laser-processing` | `generators`, `mapping`, `paths`, `sampling`, `validation`, `budget` | Pure evaluation from model inputs and prior scan state to validated samples or an explained rejection. Include a portable virtual DAC with an injected clock for tests and the browser. |
| `laser-playback` | `plugin`, `parameters`, `layers`, `transitions`, `schedule`, `preview` | Bevy integration, merged fixture values, show-time evaluation, per-projector work and publication of preview and output frames. Use SystemParams to group ECS dependencies. |
| `output_laser` | `service`, `binding`, `queue`, `health`, `adapters` | Native workers, device claims, transport clocks, authorization, cancellation and device feedback. Keep vendor libraries behind their adapters. |

Keep model and processing portable. Follow the shared `fixture-model` approach for native and WASM evaluation. Compose playback and native services in the runtime so processing never depends on transport or the UI. The embedded demo uses the virtual sink only.

| Existing integration | Planned change |
| --- | --- |
| `fixtures`, `fixture-model`, `programming`, `selection` | Reuse fixture identity, grouping, attributes, presets and targeted intensity scaling. Avoid allocating DMX slots for scan samples. |
| `cues`, `clips`, `composition`, `fx`, `timeline`, `tempo`, `timecode` | Resolve active sources and transitions on the existing show clock. Feed merged controls to playback once per evaluation. |
| `showfile`, `references`, `undo` | Persist creative definitions and logical mappings, track dependents and restore references atomically on undo. Exclude physical authorization and transient queues. |
| `wasm-bridge`, `browser-runtime`, `websocket` | Share model types, expose commands and publish bounded preview snapshots and diagnostics to subscribed clients. |
| `scene-objects`, `webui/features/visualizer` | Resolve aperture pose and intersections, reuse scene geometry, preview scheduling, quality profiles and GPU timing. |
| `service_host`, `io` | Reuse worker lifecycle primitives. Evaluate the shared tick grid for host scheduling. Measure device clocks separately. |

### Frame contract

Keep editable paths in normalized pattern coordinates. Define the origin, positive axes, rotation direction and units once. Map them through layer transforms and the selected zone into calibrated scanner coordinates. Derive world-space rays from the projector pose and optical model. Exercise center, corners, mirrored axes and rotated fixtures in tests to catch double inversion.

Each frame carries projector and binding identity, calibration revision, playback generation, sequence number, intended presentation time, expiry, point rate and ordered samples. Each sample contains X, Y, RGB and explicit blanking. Derive sample time from its index and point rate. Keep source layer and path ranges for inspection without duplicating the whole drawing per sample.

Use show time for animation and a monotonic clock for delivery deadlines. A seek changes the show-time mapping and invalidates queued work. Validate the boundary from the actual preceding output state. If the predecessor is unknown or a frame is skipped, inhibit continuation until a validated blanked restart is possible. Reject stale generations even if a late worker finishes successfully.

## Authoring and live operation

Use one Laser Designer entry in the layout switcher, following Boards. Keep selection, viewport, focus and draft edits local across layout switches. Share saved assets through the showfile. Use the same animated pattern pool in the Designer and as a dockable performance panel. Render visible thumbnails at a limited cadence. A thumbnail, draft or preview has no physical output destination.

| Work area | Interaction and scope |
| --- | --- |
| Generators | Extend the starter set with arcs, polygons, sheets, grids, beam arrays, spirals and Lissajous curves. Expose repetition, symmetry, distortion, color cycling and phase to FX. Evaluate audio-reactive modulation through existing audio and beat sources. |
| Vector canvas | Edit polylines and Bézier handles, open or close paths, snap, align, group, mirror, reverse and reorder. Assign solid colors or gradients. Show the return move on closed and repeated frames. |
| Layers and animation | Duplicate a pattern instance without copying its source. Edit layer transforms, opacity, timing, direction, speed and keyframes. Scrub locally and apply saved changes to live playback explicitly. |
| Asset exchange | Preserve editable generators and animation in native assets. For ILDA frames retain order, colors and blanking. For SVG flatten supported outlines with bounded error. Report unsupported constructs and validate imported data before playback. Evaluate frame export separately from editable asset exchange. |
| Performance | Launch, flash, latch and stop through desk actions. Expose safe creative controls to MIDI and OSC. Support quantized clips, per-group overrides, chases, spatial distribution and mirrored pairs. Keep safety configuration outside those actions. |

Store patterns once and reference them from layers. Show affected cues and clips before replacing or deleting a shared pattern. A missing reference inhibits the affected output and identifies the missing asset. On tour, retain logical destinations and creative overrides, then bind local projectors and verify each zone again.

### Programmer attributes

Define units, ranges, defaults and merge behavior alongside each fixture parameter. Expose only controls supported by the selected generator. Preserve inactive overrides when switching patterns so a cue can restore them.

| Group | Candidate controls | Playback rule |
| --- | --- | --- |
| Intensity | Intensity, shutter, strobe | Apply targeted masters once. A closed shutter forces blanking. Limit strobe to validated timing capabilities. |
| Color | RGB, hue, saturation, palette | Resolve palette references and modulation into one color per sample before device compensation. |
| Position and geometry | X, Y, rotation, width, height, scale, skew, spread | Apply creative transforms before mapping to the calibrated zone. |
| Content | Pattern, frame index, animation progress | Keep pattern selection discrete. Allow scrubbing through normalized progress. |
| Motion and FX | Speed, direction, phase, repetition, symmetry, distortion, color cycling | Derive phase from show time. Use group order for offsets. Treat repetition count as discrete and recalculate the budget. |

## Transition rules

Resolve transitions before final scan generation. A mix of two drawings shares one projector's time budget. Validate all intermediate frames and the move between consecutive frames.

| Transition | Evaluation | Failure or edge case |
| --- | --- | --- |
| Cut | End the outgoing path, blank, move to the incoming start and resume with validated timing. | Test widely separated endpoints and a loop back to the first frame. |
| Fade through black | Fade outgoing intensity to zero, perform the blanked move, then fade in. | Use as the proposed default for unrelated shapes. Preserve enough time for travel even at short cue durations. |
| Parameter fade | Interpolate compatible generator controls using desk timing and regenerate the path. | Treat discrete pattern changes as switches. Test angular wrap, zero scale and interrupted fades. |
| Crossfade | Evaluate both layers with complementary weights and include travel between them. | Preflight the overlap. Offer a fade through black if the combined scan cannot fit. Reject an invalid live frame. |
| Path morph | Require explicit correspondence, matching topology, direction and compatible blanking. Resample matched paths before interpolation. | Reject incompatible paths and flag the mismatch. Never pair unrelated raw samples by index. |

On interruption, start from the evaluated layer state. On a seek or timecode jump, discard obsolete scheduled frames and evaluate at the target time. A creative fade cannot delay blackout. Test reverse playback, repeated Go, release during overlap and a mask crossing that occurs only midway through a transition.

## Scan processing and point budgets

For each projector, compose layers, map zones, apply geometric correction and split every segment at exclusions. Tessellate curves to the selected tolerance. Optimize order and direction only where allowed. Distribute samples under scanner movement constraints, account for corners and endpoints, insert blanked travel and compensate color timing. Recheck the complete timed result after quantization, including the return move and accumulated dwell across frames.

For a point rate P and target refresh F, the maximum whole samples per scan are `floor(P / F)`. A scan of N samples takes `N / P` seconds. Its theoretical repeat rate is `P / N` for N greater than zero. An empty scan requests blanking. Rendering FPS, engine ticks, requested refresh and measured DAC playback rate are separate values.

Example for a virtual projector at 30,000 points/s targeting 30 Hz, with each point counted once by primary purpose.

| Sample category | Count |
| --- | ---: |
| Visible geometry | 600 |
| Corner and endpoint compensation | 76 |
| Blanked travel including return | 120 |
| Additional blanking and color timing | 28 |
| **Total** | **824** |

The budget is 1,000 points, leaving 176. The scan takes about 27.47 ms and could repeat at about 36.4 Hz before transport overhead. Adding 220 points during a crossfade produces 1,044 points and about 28.7 Hz, missing the target. Count actual blanked flags separately for the displayed blanking percentage. Never fill spare time by holding a lit endpoint.

Report costs per layer and shared travel between layers. First try legal path reordering and simplification within the configured error tolerance. Recompute timing and validate again. If the target still cannot be met, show the excess and offer fewer layers or a simpler transition. Reject an infeasible output frame and request blanking. Never silently raise device speed, omit required compensation or truncate a scan. Test exact capacity, one sample over, zero points and highly fragmented paths. Point counts alone cannot establish safe scanner motion or exposure.

## Visualizer and engineering view

Use the existing Three.js scene and fixture transforms. For consecutive illuminated samples, build swept triangles from the aperture to the two rays' termination points. Break the strip at blanked travel, occlusion discontinuities and frame gaps. Preserve RGB changes, divergence and overlapping beams. Accumulate a bounded history in scan time to approximate persistence in haze. Clear history on discontinuities and expose a persistence-off inspection mode.

Keep idealized artwork, processed commands and device feedback visibly distinct. Default to processed commands. For alignment, draw surface hits and clipped traces on walls, floors and scene objects. Defer dedicated graphics projection, text, logos and raster tracing. Scale preview detail and intersection sampling to GPU capacity without changing validation or output samples.

| Engineering overlay | Operator question | Acceptance example |
| --- | --- | --- |
| Aperture, axes, scan envelope and calibrated zone outlines | Which projector and transform put this beam here? | Mirroring a fixture reverses the expected axis exactly once. |
| Ordered points, direction arrows, colored strokes and dashed blanked travel | Where does the scanner move between strokes? | Two strokes show a dashed connection in inspection and no luminous bridge in haze. |
| Exclusion masks, restricted volumes, ray hits and termination markers | Which paths cross a restricted area or lack a modeled termination? | A line with both endpoints outside a mask still shows the excluded middle. |
| Point-density and dwell heatmaps | Where do samples accumulate over time? | A repeated corner spanning two frames remains visible in the rolling window. |
| Rejection and clipping markers | Which layer, path and sample triggered the warning? | Selecting a warning highlights the same event in the 2D canvas, 3D scene and point list. |

Freeze a diagnostic snapshot locally and step through samples, reading coordinates, RGB, blanking, time and source path. Freezing the inspector must never pause the hardware worker or repeat a live point. Label advisory 3D intersections separately from enforced masks. Neither simulated brightness nor sample density measures human exposure.

## Calibration and zoning

Bind each named destination to a projector and define its usable boundary, orientation, inversion, geometric correction and exclusions. Preview alignment using boundary, grid and axis test patterns. Test patterns use the same validation and authorization path as show content. Keep preview available while physical output is inhibited.

Validate geometry for nonfinite coordinates, degenerate mappings, invalid polygons and ambiguous overlaps. Exclusions take precedence. Check the full path after transformation and again after compensation. Blanked travel must still obey scanner motion limits. Validate zone edges, narrow exclusions, grazing segments and a transition across two zones. Revoke approval when pose, mapping, optical limits, masks or device identity changes.

An enforced mask acts in projector space. A scene volume is an advisory check unless its mapping to a verified projector exclusion is explicitly established. A moved scene object must flag affected assumptions for review. Never infer safe audience exposure from the virtual scene.

## Output service responsibilities

Use `service_host::WorkerSlot` for native worker lifetime. Keep device traffic off UI and engine threads. Schedule batches against monotonic deadlines and the device's actual buffer model. Do not schedule a host callback per point. Keep a bounded queue per device and a separate high-priority inhibit path. A slow preview client may skip snapshots without changing playback.

| Responsibility | Service behavior |
| --- | --- |
| Discover and bind | Enumerate USB or network devices, reconcile stable identities with configured endpoints, detect duplicates and require an exclusive claim. Never reassign by discovery order. |
| Negotiate capabilities | Record supported point rates, sample format, coordinate ranges, color depth, packet limits, buffer reporting, clock support, stop semantics and watchdog behavior. Reject unsupported configurations. |
| Configure and stream | Set the verified rate, encode validated samples and account for every queued batch. Reject stale identities, revisions and deadlines at submission. Keep the adapter from changing sample order or timing. |
| Buffer and apply backpressure | Bound pending work by time and points. Track host and device queues separately. Derive refill thresholds from measured jitter and cancellation latency. Inhibit on loss of continuity. |
| Synchronize | Schedule projectors for a common presentation time. Estimate transport latency, device clock offset, skew and drift where observable. Mark estimates and unsupported feedback. Never correct drift by dropping arbitrary samples. |
| Monitor and recover | Track producer freshness independently of connection health. Act on reported device faults, underruns and expired frames. Invalidate queued generations before reconnecting. Require fresh verification and explicit rearming. |
| Blackout and shutdown | Latch inhibition first, stop accepting frames, discard host work, request device blanking and cancel queued output where supported. Record acknowledgement or uncertainty. Release claims after bounded shutdown. |

### Output lifecycle and fault tests

Start disarmed. Discovery permits inspection. A verified binding, current calibration, valid scan and healthy service permit an explicit arm request. Only an authorized stream can emit. Clearing a fault or a blackout returns to disarmed. A cue, saved show, reconnect or worker restart cannot authorize output.

| Injected event | Expected result |
| --- | --- |
| Stationary lit command, abnormal dwell or invalid motion | Reject the scan, inhibit the affected stream and identify the offending samples. Test across frame boundaries. |
| Producer stalls while connection remains healthy | Expire work against monotonic time and request blanking. Verify independent hardware timeout if the host itself stops. |
| Link loss with buffered data | Mark physical state unknown, discard host work and measure residual playback independently. Never infer darkness from a closed socket. |
| Device reports a scanner fault | Inhibit output and surface the fault. Commanded positions cannot detect a mechanically stuck mirror without feedback. |
| Blackout races with enqueue, retry or reconnect | Reject prior generations on every path. Verify all devices receive the stop request where reachable and no retry can resume output. |
| One projector fails during synchronized playback | Isolate the failed device, report lost synchronization and inhibit dependent grouped output. Verify independent streams remain controllable. |
| Shutdown or show replacement with pending work | Revoke authorization before teardown. Ignore late acknowledgements from the old session. |

Software blackout cannot replace physical emergency stops, interlocks, scan-fail protection, controlled beam termination or qualified installation review. Devices with unverified stop behavior remain excluded from live use.

## Diagnostics and troubleshooting

Expose a compact per-projector summary during performance and a detailed output monitor for commissioning. Timestamp samples and label each value as configured, calculated, simulated, measured or unavailable. A stale reading must show its age. Retain a bounded event history with device, frame sequence, calibration revision, reason and recovery action.

| Surface | Readouts | Investigation |
| --- | --- | --- |
| Designer | Target and estimated refresh, points used and remaining, blanked share, travel, compensation and per-layer costs | Compare a pattern alone with the peak transition cost. Jump to the most expensive path. |
| Scan inspector | Point index, time, dwell, path order, clipping, invalid motion and rejection reason | Freeze the affected frame and inspect its boundary with the previous scan. |
| Output monitor | Binding, firmware, connection, claim, configured and reported point rate, last accepted sequence and feedback age | Distinguish missing device, stale engine and device rejection. |
| Queue and timing | Host and DAC occupancy in points and milliseconds, submission latency, estimated presentation latency, drops, underruns, jitter, skew and drift | Correlate an underrun with producer delay or transport backlog. Separate preview drops from output faults. |
| Safety status | Current zone, calibration revision, active restrictions, authorization, blackout latch, pending stop and fault history | Explain why output is inhibited, which checks must pass and whether device state is known. |

For example, if the preview is smooth but one projector flickers, compare its predicted scan duration with the target, then inspect queue depth and underruns. If both are healthy, check reported device faults and timing evidence. A successful send only confirms host submission.

## Hardware qualification

Maintain one evidence record per model, firmware and transport. Record source documentation, SDK version and license, platform support, discovery and identity, timing limits, queue semantics, cancellation, fault feedback, watchdog tests, measured stop latency and unresolved limitations. Distinguish documented claims, simulator results and physical measurements. Set acceptance limits before commissioning with qualified review.

| Target | First evidence to collect | Scope |
| --- | --- | --- |
| Virtual DAC | Deterministic clock, variable queue capacity, delayed feedback and fault injection | Reference for native and WASM tests. |
| LaserCube MK2 Ethernet | Verify protocol and firmware on each available unit, then measure single-device and paired behavior | First physical adapter. |
| Ether Dream | Verify discovery, streaming, acknowledgements and buffer behavior against protocol examples | Next network adapter. Physical testing awaits hardware. |
| Helios | Check vendor SDK and USB access, platform drivers and frame submission semantics | Next USB adapter. Physical testing awaits hardware. |
| Other ILDA USB DACs | Identify each vendor protocol and evaluate existing `nusb` support | Qualify models individually. The projector connector does not define USB communication. |
| FB4 | Verify supported SDK access, redistribution terms and whether arbitrary real-time points are supported | Separate onboard content triggering over DMX or Art-Net from direct point streaming. |

DMX-controlled pattern visualization remains optional. Inspect supplied GDTF data and the existing geometry repair path only when a usable source of pattern geometry exists. Do not create proprietary pattern approximations or maintain per-model visualizer profiles.

## Verification across phases

Run deterministic Rust tests for geometry, budgets, transition boundaries and the virtual DAC with an injected clock. Compare native and WASM samples using declared numeric tolerances and exact blanking and ordering checks. Include malformed imports, large paths and repeated showfile restores.

Use the repository Playwright wrapper for native and embedded-demo workflows. Capture layout entry and exit, thumbnail animation, path edits, programming, cue playback, engineering overlays and a simulated fault. Verify visuals from fixed camera poses at known show times. Run long playback with multiple viewers, a hidden visualizer and slow subscribers. Compare engine timing, queue health, memory and GPU cost with phase 0.

Keep hardware qualification separate. Archive measurements for one and two MK2s, including the worst observed queued playback after blackout and connection loss. Repeat the applicable tests for each new adapter or firmware change. Report unobserved behavior as unknown.
