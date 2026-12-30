# Laser support plan

{{#include ../includes/human-review-disclaimer.md}}

This plan covers direct control of scanning laser projectors for concert aerial effects. The first release target is a complete virtual workflow in Nightfall, including the browser demo. The first physical target is a pair of LaserCube MK2 projectors with built-in Ethernet DACs.

## Reference show

Place four virtual RGB projectors on a truss. Design a blue fan, animate its spread, mirror the outer pair and offset the phases across the rig. Record a transition to a rotating rainbow tunnel and play it in sync with a music timeline. From the audience camera, check the moving sheets of light in haze. Inspect where they intersect the stage and how an exclusion mask changes the scan. Save, reopen and replay the show.

Use this scene for visual regression and performance tests. Adapt it to two projectors for controlled hardware tests. The audience camera is a virtual viewpoint only. Audience scanning is outside scope.

## Designing and performing

Give **Laser Designer** one full-workspace entry in the layout switcher, following Boards. Entering it should preserve the current layout and leaving should restore it. Keep the active editing view local to the device. Sharing a pattern should never switch another operator's layout.

Use a central canvas with a 2D scan view and a live 3D aerial preview. Put the pattern pool alongside it, with layer controls, properties and a collapsible scan inspector. This gives designers room to compare the path with the effect in haze. The cost is managing selection, focus and unsaved edits across layout switches. Keep the editor session alive across switches and use the existing undo and reference systems.

Make the **pattern pool with animated thumbnails** available as a regular panel too. Operators can browse and audition patterns without leaving their performance layout. Render only visible thumbnails at a bounded refresh rate. Previewing, editing a draft or opening a layout must never send projector commands. Require an explicit action to apply edits to live playback.

Start with lines, fans, circles, tunnels and waves. Expose spread, rotation, scale, position, symmetry, repetition, phase, speed, color and intensity. Add arcs, polygons, spirals, beam arrays and editable paths as the aerial workflow requires them. Support path direction, blanked travel, control points and per-path color. Evaluate ILDA frame import and SVG outlines for reusable scan shapes. Defer text, logo projection, raster tracing and architectural mapping.

## Show and installation model

| Object | Responsibility |
| --- | --- |
| Projector | A selectable fixture with a scene pose, aperture, scan limits and color capabilities. It can run virtually with no device bound. |
| Pattern | A reusable generator, vector path or frame sequence stored in the showfile. |
| Layer | A playing instance of a pattern with its own timing, transforms and effects. |
| Zone | A named destination with per-projector calibration, permitted boundaries and exclusions. |
| Output | A binding to a particular physical device, with transport capabilities and live health. |

Keep creative assets and logical zone references portable. A touring show should retain its cues when a venue changes. Require fresh verification of bindings, calibration and restrictions at the venue. Missing or ambiguous mappings inhibit physical output. Never serialize an armed state.

Use the existing patch, selection, groups, programmer, presets, cues, clips, FX, tempo, timeline and timecode systems. Apply targeted intensity masters once per projector. Let the desk animate layer parameters and stagger projectors using normal selection order. Keep device bindings, safety limits and authorization outside cue recall, macros and automation.

For unrelated shapes, start with cuts using blanked travel and fades through black. Interpolate compatible generator parameters. Allow overlapping layers and crossfades only within the combined scan budget. Validate transitions across frame boundaries, including seeks, loops and abrupt cue changes.

## From pattern to scanner

1. Evaluate the show clock, active layers and merged fixture parameters for each projector.
2. Generate colored paths in normalized pattern coordinates. Apply layer transforms, zone mapping and calibrated geometric correction into projector coordinates.
3. Split paths at exclusion boundaries. Order paths, tessellate curves and insert blanked travel between disconnected sections. Account for scanner motion limits, corner dwell and color timing.
4. Validate the final timed positions, colors and blanking, including motion from the previous frame. Reject invalid scans before submission. No adapter may silently alter geometry or timing outside the validated limits.
5. Feed the processed scan to the inspector and 3D Visualizer. Only the authorized native output service may forward it to a device. Keep preview rendering independent of transport timing.

The point budget includes travel and compensation. At 30,000 points per second and 30 refreshes per second, a frame has 1,000 points total. This is a capacity example. Actual limits depend on the projector, scan angle and motion. Show the estimated refresh rate, points used, travel share and reasons for rejection. Never remove safety blanking to fit a budget.

### 3D Visualizer

Render swept geometry from the projector aperture through consecutive illuminated samples. A line produces a sheet and a circle produces a hollow cone. Break the geometry at blanked moves. Account for color, divergence, haze, persistence and scene occlusion. Show surface intersections and termination points where they help aim aerial effects. Dedicated graphics projection can wait.

Default to the processed scan. Label the optional idealized design view clearly. Overlay scan direction, blanked paths, dwell, zone boundaries and restricted volumes on demand. Distinguish a simulated scan from confirmed device telemetry. The preview cannot certify exposure or physical beam containment.

Reuse the Three.js renderer, scene objects, quality profiles and GPU timing tools. Bound preview sampling independently of scan generation. Test multiple projectors, hidden panels and slow clients so that rendering load cannot stall output.

## Zoning and fault handling

Give each projector named zones with orientation, axis inversion, geometric correction, inclusion boundaries and exclusion masks. Use 3D restricted volumes to flag intersections with balconies, performer positions and audience areas. Distinguish advisory scene overlays from enforced projector-space masks. Test entire illuminated segments, including crossings where both endpoints lie outside an exclusion. Revalidate after transforms and timing compensation.

| Condition | Required behavior |
| --- | --- |
| Stationary illuminated command, excessive dwell or invalid coordinates | Reject the affected scan, request blanking and report the offending location and reason. Check accumulated dwell across frames. |
| Stale frames, engine stalls, underruns or lost connection | Stop accepting stale data, request blanking where reachable and inhibit restart. Verify independent device watchdog behavior. |
| Scanner fault | Act on available hardware feedback. Commanded motion cannot prove actual mirror motion. Require independent physical scan-fail protection. |
| Software laser blackout | Prioritize blanking over playback, discard pending frames and cancel buffered device output where supported. Latch until explicitly cleared. Clearing alone must never restart emission. |
| Startup, show load, reconnect, device replacement or calibration change | Keep affected outputs disarmed until the operator verifies configuration and explicitly authorizes output. |

Measure how long queued samples can continue after blackout or link failure for each device and firmware. Display uncertain output state when confirmation is unavailable. Keep devices with unverified failure behavior out of live service. Physical emergency stops, interlocks, beam termination and qualified installation review remain independent of Nightfall. Software blackout is an operator convenience and cannot guarantee a stop after a network or host failure.

## Engine boundaries

Follow the shared Rust and WASM approach used by [fixture-model](../domains/fixtures-and-output.md). Evaluate existing geometry libraries, vendor SDKs and the USB output stack's `nusb` dependency before adding transport or geometry code.

| Proposed crate | Responsibility |
| --- | --- |
| `laser-model` | Portable pattern, layer, projector, zone and timed sample types. |
| `laser-processing` | Deterministic geometry, optimization, scan validation and diagnostics in native and WASM builds. |
| `laser-playback` | Bevy integration, cue and FX evaluation, show timing and per-projector frame production. |
| `output_laser` | Native device discovery, exclusive ownership, bounded queues, synchronization, authorization, fault handling and adapters. |

Keep point streams separate from DMX universes. Use the existing service lifecycle and expose device identity, buffer depth, latency, refresh rate, dropped frames, synchronization drift and inhibition reasons to the desk. A virtual DAC should simulate queue timing, faults and cancellation without physical communication.

## Delivery and acceptance

| Phase | Deliverable | Evidence to advance |
| --- | --- | --- |
| 0. Feasibility | Define coordinates, timing, sample format and fault behavior. Verify LaserCube MK2 protocol access, firmware differences, SDK licensing, queue controls and watchdog capabilities. | Document the device capabilities and unknowns. Establish deterministic scan examples and performance baselines. |
| 1. Virtual aerials | Virtual patch, generators, full-workspace Designer, animated pool, scan processing, haze rendering and showfile persistence. | Compare a fan and tunnel in native and browser playback. Verify blanked gaps, layout restoration, undo and save/reload. |
| 2. Desk playback | Selection, masters, presets, cues, FX, clips, beat sync and timelines. | Run the four-projector reference show, including transitions, timeline seeks and simultaneous layers. |
| 3. Calibration and safeguards | Zone editor, scan inspector, complexity limits, blackout, monitoring and fault injection. | Exercise boundary crossings, dwell, stale data, disconnection, queued frames and recovery on the virtual DAC. Verify no automatic restart. |
| 4. LaserCube MK2 | Commission one Ethernet device, then both available units under controlled conditions with independent physical safeguards. | Verify identity, routing, timing, blackout latency, link loss and reconnection. Measure drift and isolate a single-device fault. Require qualified review before live use. |
| 5. Expansion | Prioritize Ether Dream, then Helios, then other USB DACs by demand. Investigate FB4 interface and licensing separately. | Record simulated and physical results separately for each adapter. Require hardware verification before claiming live support. |

Ether Dream and Helios hardware is currently unavailable for testing. ILDA projector connections do not imply a common USB protocol. For FB4, verify whether the supported interface permits arbitrary point streaming or only control of onboard content.

**DMX-controlled pattern visualization is optional follow-up work.** The current GDTF repair path converts laser geometry to plain geometry and drops protocols. Revisit it only if supplied metadata or existing libraries make useful visualization straightforward. Verify that actual pattern data is available before drawing a scan. Otherwise retain ordinary fixture control and omit the pattern preview. Do not build or maintain custom per-model pattern profiles.
